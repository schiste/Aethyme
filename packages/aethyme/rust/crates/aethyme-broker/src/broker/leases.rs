use super::*;

mod agent_listing;
mod checkout_stamp;
mod claim_budget;
mod close_attempt;
mod close_attempts;
mod close_judgement;
mod close_observations;
mod close_waits;
mod commit_args;
mod commit_failure;
mod decline_codes;
mod decline_policy;
mod directory_scan;
mod early_look;
mod exec_entry;
mod exec_mode;
mod exec_runner;
mod exec_supervision;
mod first_look;
mod follow_up;
mod guarded_commit;
mod head_reads;
mod keep_codes;
mod landed_checks;
mod landed_decline;
mod landed_precheck;
mod lease_claim;
mod lease_index;
mod lease_planning;
mod lease_refresh;
mod no_work;
mod operation_receipts;
mod overlap_views;
mod ownership_audit;
mod path_audit;
mod preparation_exec;
mod proof_budget;
mod proof_grant;
mod proof_memo;
mod proof_timeouts;
mod proof_unprovable;
mod pull_request_evidence;
mod release_answers;
mod release_grace;
mod release_queries;
mod release_requests;
mod resource_pressure;
mod session_scopes;
mod spawn_errors;
mod submit_audit;
mod unresolved_operations;
mod worktree_directories;
mod worktree_report;

use checkout_stamp::{abandonment_checkout_stamp, checkout_git_dirs, read_optional};
use claim_budget::lease_claim_preparation_budget_ms;
#[cfg(test)]
use claim_budget::lease_claim_preparation_budget_ms_from;
#[cfg(test)]
pub(crate) use close_observations::is_broker_state_file;
use close_observations::{process_use_verdict, worktree_unclean_counter};
use close_waits::{
    session_deadline_within, stale_receipt_keep_ignorable, stale_receipt_quiet_ms,
    stopped_listing_decline,
};
pub(crate) use commit_args::validate_session_commit_args;
use decline_policy::keep_with;
#[cfg(test)]
use directory_scan::collect_worktree_directory_entries;
use directory_scan::{scan_worktree_roots, size_unclaimed_directories};
use exec_mode::select_guarded_exec_mode;
use head_reads::{index_identity, read_head_commit, read_ref_commit};
use lease_index::{
    holder_has_overlapping_active_lease, implicit_lease_paths, index_active_lease_paths_by_holder,
};
use proof_budget::landed_proof_base_budget;
#[cfg(test)]
pub(crate) use proof_budget::landed_proof_session_budget_for_test;
use proof_budget::proof_timeout_streak_counter;
pub(crate) use proof_budget::{doubled_proof_budget, long_proof_grant};
use proof_memo::{
    current_checkout_head, landed_proof_memo_key, landed_search_memo_key,
    landed_search_memo_miss_counter,
};
pub(crate) use spawn_errors::exec_command_spawn_error;
use spawn_errors::{map_guarded_exec_supervisor_error, map_preparation_exec_supervisor_error};

const DEFAULT_LEASE_CLAIM_PREPARATION_BUDGET_MS: u64 = 30_000;

const LEASE_CLAIM_PREPARATION_BUDGET_ENV: &str = "AETHYME_BROKER_LEASE_CLAIM_PREPARATION_BUDGET_MS";

const SESSION_COMMIT_STATUS_BUDGET: std::time::Duration = std::time::Duration::from_secs(15);

const SESSION_COMMIT_PATH_OUTPUT_CAP: usize = 8 * 1024 * 1024;

const SESSION_COMMIT_PATH_FIELD_CAP: usize = 16_384;

const SESSION_COMMIT_PARENT_OUTPUT_CAP: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorktreeDirectoryScan {
    Complete,
    Incomplete,
    DeadlineReached,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AbandonedSessionCloseOutcome {
    Closed,
    NotDue,
    Changed,
    ActiveProcess,
    HolderUnavailable,
    LeaseHeld,
    LeaseUnavailable,
    WorktreeActivityUnavailable,
    LifecycleBusy,
    DatabaseBusy,
    OperationGuardBusy,
    OperationActive,
    OperationEvidenceUnavailable,
    /// Artifact-use markers saved before a device renumber keep the checkout
    /// (rule `legacy_marker_device_renumber`); the count is how many. They
    /// need review, so this stays actionable instead of reading as live work.
    LegacyArtifactMarkers(usize),
    /// The landed-session lane kept the session open for a recorded reason.
    LandedDeclined(LandedSessionDecline),
}

/// Why the landed-session lane kept one open session. Every reason keeps the
/// session and its checkout; `code` is the machine-readable name counted in
/// `AutoCleanupReport::landed_sessions_declined` and `broker status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum LandedSessionDecline {
    /// Session or worktree activity is newer than the landed window.
    RecentActivity,
    /// The session row changed, or was closed, while it was checked.
    Changed,
    /// The broker-spawned process, or a holder whose identity could not be
    /// re-read, is still running.
    ProcessAlive,
    /// The recorded holder runs, its task lease is current or absent, and it
    /// has not moved on: this is its latest session, or it was bound
    /// elsewhere only before this session's last activity
    /// (`holder_alive_current`).
    HolderAlive,
    /// No holder was recorded, or it is a shared agent service, so its
    /// absence from this session cannot be proved.
    HolderUnbound,
    /// The recorded holder could not be checked.
    HolderUnknown,
    /// An explicit lease still holds.
    LeaseHeld,
    /// Explicit lease liveness could not be checked.
    LeaseUnknown,
    /// The checkout, its Git metadata or its HEAD could not be read.
    WorktreeUnavailable,
    /// Another lifecycle operation, session command or database writer was busy.
    Busy,
    /// A gate, operation, preparation or process still uses the session.
    OperationActive,
    /// Operation or process-use evidence could not be established.
    OperationUnknown,
    /// Retention or cleanup policy could not be read.
    PolicyUnavailable,
    /// `[cleanup] auto_remove = false`: closing would strand the checkout.
    AutoRemoveDisabled,
    /// The checkout matches a `[cleanup]` keep pin.
    Pinned,
    /// A pull request linked to the session is not merged.
    PullRequestUnmerged,
    /// The session never moved past its base and nothing records a landing.
    NoSessionCommits,
    /// No merged pull request, representation or ancestry suggests a landing,
    /// so the content search is not attempted.
    NoLandingEvidence,
    /// The landing rule `finish` uses does not account for every commit.
    NotLanded,
    /// The landing rule could not be evaluated.
    LandingUnknown,
    /// Uncommitted, untracked or in-progress content, or a stash.
    WorktreeUnclean,
    /// HEAD or the worktree's index/HEAD activity changed between the proof
    /// and the close: the agent committed or worked meanwhile.
    MovedBeforeClose,
    /// The fetched default branch moved after the proof; the next lap proves
    /// the landing again against the new tip.
    UpstreamMoved,
    /// The pass deadline ran out before the proof finished. The cursor stays
    /// on the session so a later pass, usually the background worker, takes it.
    BudgetExhausted,
    /// This one session's proof ran past [`LANDED_PROOF_SESSION_BUDGET`]
    /// while the pass still had time: the evidence is inconclusive, so the
    /// session is kept, and the lane moves on to the next session instead of
    /// spending its whole share on this one. A later lap asks again.
    ProofTimedOut,
    /// The merged-pull-request window closes only sessions the broker
    /// spawned; an adopted checkout is someone's own and waits for the
    /// ordinary landed window.
    Adopted,
    /// The live holder moved on to a newer session, but a process (the
    /// holder, a child, anything) has its working directory or an open file
    /// in this checkout.
    HolderAliveInUse,
}

/// Why one automatic close kept a session open: one reason per exit of the
/// close path other than the close itself. The abandonment window counts it
/// as `session_abandonment_kept_<code>` and `broker status` shows the counts
/// under `landed_session_retirement.abandonment.kept`, so a reader can tell
/// which check holds sessions that are far past the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum AbandonmentKeepReason {
    /// `session_abandoned_after_hours` is zero.
    WindowDisabled,
    /// The session row, its holder binding or its status changed while it
    /// was judged, or the close transaction found it changed.
    Changed,
    /// The broker-spawned process recorded on the session still runs.
    SessionPidAlive,
    /// A follow-up session the landed windows protect, while the abandonment
    /// window is the shorter one.
    FollowUpProtected,
    /// The checkout's Git activity metadata could not be read.
    WorktreeActivityUnavailable,
    /// Session or checkout activity is newer than the window.
    RecentActivity,
    /// Past the abandonment window, but not past the window of what closing
    /// would put at risk (`[cleanup] stale_*_close_after_hours`: landed,
    /// pushed but unmerged, unpushed or uncommitted work).
    WorkClassNotDue,
    /// The recorded holder could not be checked.
    HolderUnknown,
    /// This command was refused the process listing (a sandboxed caller), so
    /// no holder could be checked in it.
    HolderProcessTableDenied,
    /// The recorded holder runs and this is still its session.
    HolderAliveCurrent,
    /// A live holder whose task lease expired could not be re-read.
    HolderRecordUnavailable,
    /// A live holder whose task lease expired is a shared agent service.
    HolderSharedService,
    /// A live holder's task lease no longer reads as expired under the claims.
    TaskLeaseCurrent,
    /// An admitted session command holds the task operation guard.
    OperationGuardBusy,
    /// The task operation guard could not be tried.
    OperationGuardUnavailable,
    /// A running `broker start` has reserved the checkout's path.
    StartReserved,
    /// Another lifecycle operation holds the repository lifecycle claim.
    LifecycleBusy,
    /// The pass deadline ran out during the running-work checks.
    DeadlineReached,
    /// The re-checks under the lifecycle claim, just before the close, took
    /// longer than the close may hold that claim.
    CloseClaimBudget,
    /// The working-tree status the work class depends on could not be taken
    /// to the end (its deadline cut it, or Git failed): the session was not
    /// examined this pass, and nothing about its work is recorded.
    WorkingTreeNotExamined,
    /// A gate runs for the session.
    GateRunning,
    /// The gate inventory could not be read or verified.
    GatesUnknown,
    /// A coordinated operation of the session is unresolved.
    OperationUnresolved,
    /// The coordinated-operation journal could not be read.
    OperationsUnknown,
    /// A submission is still being simulated, gated or promoted.
    MergeQueueActive,
    /// The merge queue could not be read.
    MergeQueueUnknown,
    /// Dependency preparation runs for the session.
    PreparationInProgress,
    /// The preparation configuration is invalid.
    PreparationInvalid,
    /// The preparation status could not be read.
    PreparationUnknown,
    /// The recorded checkout path is not a plain directory.
    CheckoutNotDirectory,
    /// An artifact producer uses the checkout, or its marker is contended.
    ArtifactProducerActive,
    /// The artifact-use protocol could not be read.
    ArtifactProtocolUnavailable,
    /// Artifact-use markers saved before a device renumber.
    LegacyArtifactMarkers,
    /// A process has its working directory or an open file in the checkout.
    OpenFilesInCheckout,
    /// The open-file observation failed or was incomplete.
    OpenFilesUnavailable,
    /// The pass may not take another open-file observation now.
    OpenFilesThrottled,
    /// An explicit lease still holds: its holder runs, or its stale grace has
    /// not ended.
    LeaseHeld,
    /// Explicit-lease liveness could not be assessed.
    LeaseUnavailable,
    /// A concurrent SQLite writer prevented the close.
    DatabaseBusy,
    /// Retention or cleanup policy could not be read.
    PolicyUnavailable,
    /// A landed-lane proof declined (never the abandonment window itself).
    LandedDeclined,
    /// No-work lane: an adopted session keeps the full window (its diff base
    /// is the adopted HEAD, which can carry earlier work).
    NoWorkAdopted,
    /// No-work lane: HEAD is not the session branch, the branch has commits
    /// past its diff base, or either could not be read.
    NoWorkSessionCommits,
    /// No-work lane: the checkout has uncommitted or untracked content, or
    /// its state could not be read.
    NoWorkWorktreeDirty,
    /// No-work lane: no holder was ever recorded; the full window applies.
    NoWorkHolderUnbound,
    /// No-work lane: the recorded holder runs.
    NoWorkHolderAlive,
    /// No-work lane: the holder is gone, but not yet for the stale grace.
    NoWorkHolderGoneRecently,
    /// No-work lane: the session holds an explicit claim.
    NoWorkExplicitClaim,
    /// No-work lane: the session has a merge-queue entry, or the queue could
    /// not be read.
    NoWorkMergeQueue,
    /// No-work lane: a pull request recorded for the session is not merged.
    NoWorkPullRequestOpen,
    /// No-work lane: the session's pull requests could not be read.
    NoWorkPullRequestUnknown,
    /// An exit that recorded no reason; a defect if it ever appears.
    Unrecorded,
}

/// What a landed proof established, re-checked under the claims and again
/// immediately before the close.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LandedProof {
    /// The session HEAD the landing was proved for.
    pub head: String,
    /// The fetched default-branch tip the proof used.
    pub upstream_tip: String,
    /// Which landing rule held: `representation` (recorded against the
    /// default branch), `ancestry`, or `content` (every commit accounted for
    /// by the landing search after a squash or rebase).
    pub evidence: &'static str,
    /// The landing came from the remembered proof for this head, not a fresh
    /// search; a close resting on it searches again under the claims.
    pub memoized: bool,
}

/// Sessions created before this instant (2026-10-05T00:00:00Z, a day before
/// the 0.8.21 release that started recording holders, #542) were created by
/// binaries that never recorded one. Only such a session, with no holder
/// event of any kind, is legacy.
const HOLDER_RECORDING_SHIPPED_MS: i64 = 1_791_158_400_000;

/// The base budget of one session's landed judgement inside a budgeted
/// pass: the proof, a memoized re-proof and the re-checks under the claims
/// share it. Past it the session is declined `proof_timed_out` (kept) and
/// the lane moves on: one checkout whose `git status` crawls on a loaded
/// host used to hold the whole retirement share, and with it the host slot,
/// for minutes. Each consecutive `proof_timed_out` doubles that session's
/// budget (up to what is left of the pass), and once per pass the oldest
/// timed-out session gets the rest of the lane's share, so every session is
/// eventually judged conclusively.
pub(crate) const LANDED_PROOF_SESSION_BUDGET: std::time::Duration =
    std::time::Duration::from_secs(10);

/// Meta key of the consecutive `proof_timed_out` streaks: a JSON object
/// from session id to `[streak, first timed out at (epoch ms)]`.
pub(crate) const LANDED_PROOF_TIMEOUTS_KEY: &str = "landed_lane.proof_timeouts";

/// Streaks remembered at most; the oldest first-timeouts go first.
const LANDED_PROOF_TIMEOUTS_MAX: usize = 4_096;

/// Meta key of the sessions that still timed out with a long-budget grant:
/// a JSON array of session ids, shown by `broker status`.
pub(crate) const LANDED_PROOF_UNPROVABLE_KEY: &str = "landed_lane.proof_unprovable";

/// Meta key counting likely-landed passes that had a session to grant.
const LANDED_PROOF_GRANT_PASSES_KEY: &str = "landed_lane.grant_passes";

/// Every this many such passes the grant runs first instead of last.
pub(crate) const LANDED_PROOF_GRANT_FIRST_EVERY: u64 = 4;

/// Doublings at most: the pass deadline caps the budget long before.
const LANDED_PROOF_MAX_DOUBLINGS: u32 = 16;

thread_local! {
    /// The session this thread's lane granted the rest of its share to.
    static LONG_PROOF_GRANT: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}

/// While held, `session_id`'s landed judgements on this thread are bounded
/// by the pass deadline only (the long-budget grant).
pub(crate) struct LongProofGrant(Option<i64>);

impl Drop for LongProofGrant {
    fn drop(&mut self) {
        LONG_PROOF_GRANT.with(|cell| cell.set(self.0));
    }
}

#[cfg(test)]
thread_local! {
    /// Test seam: the base per-session budget, for one session id or (with
    /// `None`) for every session, instead of [`LANDED_PROOF_SESSION_BUDGET`].
    static LANDED_PROOF_SESSION_BUDGET_FOR_TEST:
        std::cell::Cell<Option<(Option<i64>, std::time::Duration)>> =
        const { std::cell::Cell::new(None) };
}

/// Restores the previous test budget when dropped.
#[cfg(test)]
pub(crate) struct LandedProofSessionBudgetRestore(Option<(Option<i64>, std::time::Duration)>);

#[cfg(test)]
impl Drop for LandedProofSessionBudgetRestore {
    fn drop(&mut self) {
        LANDED_PROOF_SESSION_BUDGET_FOR_TEST.with(|cell| cell.set(self.0));
    }
}

/// Which window and which proofs an automatic close uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionCloseLane {
    /// `session_abandoned_after_hours`: idleness and a gone or unbound holder.
    Abandonment,
    /// `session_landed_after_hours`: the landed proof as well.
    Landed,
    /// `session_merged_after_hours`: the landed proof, a spawned session,
    /// every recorded pull request merged, idleness counted from the later of
    /// the last activity and the last merge, and no gate, queue entry,
    /// operation, preparation or artifact producer running.
    MergedPullRequest,
    /// `session_no_work_abandoned_after_hours`: the abandonment window's
    /// checks for a session that never did any work, plus, re-checked under
    /// the claims: HEAD still its diff base, a clean checkout, a recorded
    /// holder gone past the stale grace, and no explicit claim, unresolved
    /// operation, running preparation, merge-queue entry or open pull
    /// request.
    NoWork,
}

#[cfg(test)]
thread_local! {
    /// Test seam between the keeps asked before the activity probe and it.
    pub(crate) static BEFORE_ACTIVITY_PROBE: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        std::cell::RefCell::new(None);
    /// Test seam: the abandonment window's early look reads as unreadable.
    pub(crate) static EARLY_LOOK_UNREADABLE: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
    /// Test seam: the pass deadline the late probe is asked under.
    pub(crate) static DEADLINE_AT_LATE_PROBE: std::cell::Cell<Option<std::time::Instant>> =
        const { std::cell::Cell::new(None) };
    /// Test seam: just after the operation claim, before anything is read
    /// again under it.
    pub(crate) static UNDER_OPERATION_CLAIM: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        std::cell::RefCell::new(None);
    /// Test seam: after the reproof and the claims, just before the landed
    /// proof is re-checked under them.
    pub(crate) static BEFORE_LANDED_RECHECK: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        std::cell::RefCell::new(None);
    /// Test seams around the abandoned-session close: after its second look,
    /// before it takes the lifecycle claim; and under the claim, just before
    /// the compare-and-set.
    pub(crate) static AFTER_SECOND_LOOK: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        std::cell::RefCell::new(None);
    pub(crate) static BEFORE_CLOSE_CAS: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        std::cell::RefCell::new(None);
}

/// The longest the abandoned-session close holds the repository lifecycle
/// claim before its compare-and-set; past it the session waits for a pass.
const ABANDONED_CLOSE_CLAIM_BUDGET: std::time::Duration = std::time::Duration::from_secs(4);

/// What a commit, a reset, a checkout of another branch or a staged change
/// in a session's checkout moves: its HEAD commit, the session branch's tip
/// and the identity of the checkout's index file. Read from files only (no
/// Git), so taking it under the lifecycle claim is a few reads. A part that
/// is not there (no checkout, no such branch, no index) is `None`, which
/// compares equal only to another `None`; a part that is there but cannot
/// be read or understood makes the stamp `unreadable`, and the close keeps
/// the session.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AbandonmentCheckoutStamp {
    head: Option<String>,
    branch_tip: Option<String>,
    index: Option<IndexIdentity>,
    unreadable: bool,
}

/// An index file's `(device, inode, modification seconds, nanoseconds,
/// length)`.
type IndexIdentity = (u64, u64, i64, i64, u64);

/// The deadline for the read-only and Git-backed preparation before an
/// explicit lease claim is committed. The SQLite claim transaction itself is
/// not interrupted: the deadline is checked immediately before that write.
struct LeaseClaimPreparation {
    deadline: std::time::Instant,
    budget_ms: u64,
    git_timeout_generation: u64,
}

struct GuardedExecOptions {
    stdout: std::process::Stdio,
    supervised_timeout: std::time::Duration,
    record_receipt: bool,
}

pub(crate) struct GuardedExecCliReport {
    pub report: GuardedExecReport,
    pub receipt_id: String,
    pub command_ran: Option<bool>,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct GuardedCommitCliReport {
    pub execution: GuardedExecReport,
    pub execution_receipt_id: String,
    pub head_before: String,
    pub head_after: Option<String>,
    pub committed_paths: Option<Vec<String>>,
    pub committed_ownership: Option<OwnershipAuditReport>,
    pub post_commit_audit_error: Option<String>,
    pub post_commit_audit_complete: bool,
    pub ok: bool,
    pub command_ran: Option<bool>,
}

#[derive(Debug, Clone, Copy)]
enum GuardedExecDispatchEvent {
    Started,
    NotStarted,
    OutcomeUnknown(&'static str),
}

/// Hint appended to a spawn failure when the whole command line reached `exec`
/// as one argument that looks like a shell command: the program name is then
/// `git status`, not `git`, and no such file exists.
const SHELL_STRING_SPAWN_HINT: &str =
    "pass the command as separate arguments, or use `-- sh -c '<cmd>'`";

#[derive(Debug, Clone, Copy)]
struct GuardedCommandResult {
    exit_code: Option<i32>,
    succeeded: bool,
    timed_out: bool,
    command_started: bool,
    process_group_cleanup: &'static str,
}

/// The paths a lease refresh records as `session`'s implicit leases, or
/// `None` where the refresh leaves them as they are.
/// Whose changed paths a lease refresh scans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChangedFilesScan {
    /// The session the command acts for, or a scan feeding a decision (a
    /// lease claim): reuses an answer only where the command already allows
    /// reuse (`agents`, `status`).
    Acting,
    /// Another session, whose paths only feed overlap reports: may reuse a
    /// watcher-proven answer in any command.
    Peer,
}

/// An ownership audit between its path checks and its verdict.
#[derive(Default)]
struct PathAudit {
    missing: Vec<String>,
    /// Other sessions' explicit leases on changed paths, before they are
    /// reported in `warned`.
    overlapping: Vec<LeaseBlocker>,
    warned: Vec<LeaseBlocker>,
    foreign: Vec<String>,
}

#[cfg(test)]
mod session_commit_argument_tests {
    use super::validate_session_commit_args;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn commit_args_refuse_hook_bypass_and_repository_routing_options() {
        for values in [
            &["-n"][..],
            &["-an"][..],
            &["--no-verify"][..],
            &["--no-ver"][..],
            &["--no-post-rewrite"][..],
            &["--no-post"][..],
            &["--amend"][..],
            &["--git-dir=/tmp/elsewhere"][..],
            &["--work-tree", "/tmp/elsewhere"][..],
            &["--namespace=other"][..],
            &["--config-env=core.hooksPath=EMPTY"][..],
            &["--config=core.hooksPath=EMPTY"][..],
            &["--exec-path=/tmp/elsewhere"][..],
        ] {
            assert!(
                validate_session_commit_args(&args(values)).is_err(),
                "{values:?}"
            );
        }
    }

    #[test]
    fn commit_args_allow_message_values_and_pathspecs_after_separator() {
        for values in [
            &["-m", "text with -n in the message"][..],
            &["-mn"][..],
            &["--message", "--no-verify"][..],
            &["--", "-n"][..],
            &["--", "--git-dir=literal-path"][..],
        ] {
            assert!(
                validate_session_commit_args(&args(values)).is_ok(),
                "{values:?}"
            );
        }
    }
}

#[cfg(test)]
mod exec_spawn_hint_tests {
    use super::*;

    fn not_found() -> std::io::Error {
        std::io::Error::from(std::io::ErrorKind::NotFound)
    }

    #[test]
    fn one_argument_that_looks_like_a_shell_command_gets_the_hint() {
        for command in [
            "git status",
            "a|b",
            "make && make test",
            "echo $HOME",
            "ls *.rs",
        ] {
            let error = exec_command_spawn_error(&[command.to_string()], not_found());
            assert!(
                error.to_string().contains(SHELL_STRING_SPAWN_HINT),
                "{command}: {error}"
            );
        }
    }

    #[test]
    fn plain_programs_separate_arguments_and_other_errors_get_no_hint() {
        let hinted = |command: &[&str], source: std::io::Error| {
            let command = command
                .iter()
                .map(|part| part.to_string())
                .collect::<Vec<_>>();
            exec_command_spawn_error(&command, source)
                .to_string()
                .contains(SHELL_STRING_SPAWN_HINT)
        };
        assert!(!hinted(&["nosuchprogram"], not_found()));
        assert!(!hinted(&["git", "status"], not_found()));
        assert!(!hinted(
            &["git status"],
            std::io::Error::from(std::io::ErrorKind::PermissionDenied)
        ));
    }
}

#[cfg(test)]
mod worktree_inventory_scan_tests {
    use super::*;

    #[test]
    fn iterator_error_preserves_later_directories_and_marks_inventory_incomplete() {
        let root = tempfile::tempdir().unwrap();
        let first_path = root.path().join("first");
        let later_path = root.path().join("later");
        std::fs::create_dir(&first_path).unwrap();
        std::fs::create_dir(&later_path).unwrap();

        let read_entries = || {
            std::fs::read_dir(root.path())
                .unwrap()
                .map(Result::unwrap)
                .collect::<Vec<_>>()
        };
        let roots = [root.path().to_path_buf()];
        let mut complete_observations = Vec::new();
        assert!(scan_worktree_roots(
            &roots,
            &mut complete_observations,
            None,
            |root| std::fs::read_dir(root)
        ));
        assert_eq!(complete_observations.len(), 2);

        let mut entries = read_entries().into_iter();
        let first = entries.next().unwrap();
        let later = entries.next().unwrap();
        let injected: Vec<std::io::Result<std::fs::DirEntry>> = vec![
            Ok(first),
            Err(std::io::Error::other("injected directory-entry failure")),
            Ok(later),
        ];
        let mut injected = Some(injected);
        let mut partial_observations = Vec::new();
        let complete = scan_worktree_roots(&roots, &mut partial_observations, None, |_| {
            Ok(injected.take().unwrap().into_iter())
        });
        assert!(!complete);
        let observed_paths: std::collections::BTreeSet<_> = partial_observations
            .into_iter()
            .map(|entry| entry.path)
            .collect();
        let expected_paths: std::collections::BTreeSet<_> = [first_path, later_path]
            .into_iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        assert_eq!(observed_paths, expected_paths);
    }

    #[test]
    fn metadata_error_for_a_listed_entry_marks_inventory_incomplete() {
        let root = tempfile::tempdir().unwrap();
        let removed_path = root.path().join("removed");
        std::fs::create_dir(&removed_path).unwrap();
        let entry = std::fs::read_dir(root.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        std::fs::remove_dir(&removed_path).unwrap();

        let roots = [root.path().to_path_buf()];
        let mut injected = Some(vec![Ok(entry)]);
        let mut observed = Vec::new();
        let complete = scan_worktree_roots(&roots, &mut observed, None, |_| {
            Ok(injected.take().unwrap().into_iter())
        });
        assert!(!complete);
        assert!(observed.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn git_marker_metadata_error_marks_inventory_incomplete() {
        let root = tempfile::tempdir().unwrap();
        let worktree = root.path().join("worktree");
        std::fs::create_dir(&worktree).unwrap();
        std::os::unix::fs::symlink(".git", worktree.join(".git")).unwrap();

        let roots = [root.path().to_path_buf()];
        let mut observed = Vec::new();
        let complete =
            scan_worktree_roots(&roots, &mut observed, None, |root| std::fs::read_dir(root));

        assert!(!complete);
        assert_eq!(observed.len(), 1);
        assert!(!observed[0].git_marker);
    }

    /// A retired checkout's tombstone is not listed as a directory the
    /// reconcile lane must account for; a plain directory still is.
    #[test]
    fn a_tombstone_is_not_an_observed_worktree_directory() {
        let root = tempfile::tempdir().unwrap();
        let tombstone = root.path().join("retired");
        std::fs::create_dir(&tombstone).unwrap();
        std::fs::write(
            tombstone.join("ARCHIVED-SESSION.txt"),
            "aethyme: retired session checkout\n",
        )
        .unwrap();
        std::fs::create_dir(root.path().join("plain")).unwrap();
        let mut observed = Vec::new();
        collect_worktree_directory_entries(
            std::fs::read_dir(root.path()).unwrap(),
            &mut observed,
            None,
        );
        assert_eq!(observed.len(), 1, "{observed:?}");
        assert!(observed[0].path.ends_with("plain"));
    }

    #[test]
    fn expired_deadline_stops_before_a_stream_of_entry_errors() {
        let mut observed = Vec::new();
        let errors: [std::io::Result<std::fs::DirEntry>; 2] = [
            Err(std::io::Error::other("injected directory-entry failure")),
            Err(std::io::Error::other("injected directory-entry failure")),
        ];
        let expired = std::time::Instant::now() - std::time::Duration::from_secs(1);

        assert_eq!(
            collect_worktree_directory_entries(errors, &mut observed, Some(expired)),
            WorktreeDirectoryScan::DeadlineReached
        );
        assert!(observed.is_empty());
    }

    #[test]
    fn failed_unbounded_size_is_unknown_not_zero_and_does_not_hide_later_sizes() {
        let mut entries = vec![
            crate::worktree_reconcile::ReconciledDirectory {
                path: "/unreadable".into(),
                claim: crate::worktree_reconcile::DirectoryClaim::Unclaimed,
                git_marker: false,
                estimated_bytes: None,
            },
            crate::worktree_reconcile::ReconciledDirectory {
                path: "/readable".into(),
                claim: crate::worktree_reconcile::DirectoryClaim::Unclaimed,
                git_marker: false,
                estimated_bytes: None,
            },
        ];
        let mut calls = 0;
        let complete = size_unclaimed_directories(&mut entries, |_| {
            calls += 1;
            if calls == 1 {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "injected sizing failure",
                ))
            } else {
                Ok(7)
            }
        });

        assert!(!complete);
        assert_eq!(entries[0].estimated_bytes, None);
        assert_eq!(entries[1].estimated_bytes, Some(7));
    }
}

#[cfg(test)]
mod guarded_exec_mode_selection_tests {
    use super::select_guarded_exec_mode;
    use crate::inline_exec_supervisor::GenericExecMode;

    #[test]
    fn non_interactive_opt_in_forces_supervision_without_tty_probe() {
        let mode = select_guarded_exec_mode(true, || {
            panic!("opt-in must not probe the controlling terminal")
        });
        assert_eq!(mode, GenericExecMode::Supervised);
    }

    #[test]
    fn default_exec_mode_preserves_automatic_selection() {
        let expected = GenericExecMode::Legacy("test controlling terminal".into());
        let mode = select_guarded_exec_mode(false, || expected.clone());
        assert_eq!(mode, expected);
    }
}

#[cfg(all(test, not(any(target_os = "linux", target_os = "macos"))))]
mod guarded_exec_unsupported_platform_tests {
    use crate::inline_exec_supervisor::{InlineExecError, InlineExecSupervisor};
    use std::path::Path;

    #[test]
    fn supervised_runner_refuses_unsupported_platform_before_dispatch() {
        let error = match InlineExecSupervisor::start_inheriting_stdin(
            Path::new("unused-supervisor-path"),
            std::process::Stdio::inherit(),
        ) {
            Err(error) => error,
            Ok(_) => panic!("unsupported platform started the supervisor"),
        };
        assert!(matches!(
            error,
            InlineExecError::Setup(ref source)
                if source.kind() == std::io::ErrorKind::Unsupported
        ));
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod generic_guarded_exec_tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn git(root: &Path, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(root)
            .env("GIT_AUTHOR_NAME", "fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn fixture() -> (tempfile::TempDir, crate::test_storage::TestStorage, Broker) {
        let repository = tempfile::tempdir().unwrap();
        git(repository.path(), &["init", "-q", "-b", "main"]);
        std::fs::write(repository.path().join("tracked.txt"), "before\n").unwrap();
        git(repository.path(), &["add", "tracked.txt"]);
        git(repository.path(), &["commit", "-qm", "fixture"]);
        let storage = crate::test_storage::TestStorage::new();
        let broker = storage.open(repository.path()).unwrap();
        // These tests judge holder, lease and running-work evidence; the
        // per-class windows (tested in `session_auto_close`) stay out of it.
        std::fs::create_dir_all(repository.path().join(".aethyme")).unwrap();
        std::fs::write(
            repository.path().join(".aethyme/config.toml"),
            "[cleanup]\nstale_landed_close_after_hours = 1\n\
             stale_pushed_close_after_hours = 1\nstale_unpushed_close_after_hours = 1\n\
        stale_closing_notice_hours = 0\n",
        )
        .unwrap();
        (repository, storage, broker)
    }

    fn age_worktree_for_task_retirement(broker: &mut Broker, session: &crate::Session) -> i64 {
        let old_time = std::time::SystemTime::now() - std::time::Duration::from_secs(80 * 60 * 60);
        let old_ms = old_time
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let worktree = Path::new(&session.worktree_path);
        let git_dir = crate::git::checked_worktree_git_dir(worktree)
            .unwrap()
            .expect("fixture worktree has Git metadata");
        for name in ["index", "HEAD"] {
            let file = std::fs::OpenOptions::new()
                .write(true)
                .open(git_dir.join(name))
                .unwrap();
            file.set_modified(old_time).unwrap();
        }
        // Changed files count as activity too (deep edits): date them and
        // their directories back as well.
        fn age_tree(dir: &Path, then: std::time::SystemTime) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                if entry.file_name() == ".git" {
                    continue;
                }
                let path = entry.path();
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    age_tree(&path, then);
                }
                if !kind.is_symlink()
                    && let Ok(file) = std::fs::File::open(&path)
                {
                    crate::warn_unrecorded("age a fixture file", file.set_modified(then));
                }
            }
            if let Ok(file) = std::fs::File::open(dir) {
                crate::warn_unrecorded("age a fixture directory", file.set_modified(then));
            }
        }
        age_tree(worktree, old_time);
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET created_at = ?1, updated_at = ?1, last_activity_at = ?1 WHERE id = ?2",
                rusqlite::params![old_ms, session.id],
            )
            .unwrap();
        old_ms
    }

    #[test]
    fn only_broker_state_files_and_never_a_working_directory_are_broker_state() {
        let state = Path::new("/repo/.aethyme");
        let open = |descriptor: &str, path: &str| crate::reclaim::OpenFileUse {
            pid: 1,
            command: "x".into(),
            descriptor: descriptor.into(),
            file_type: None,
            path: path.into(),
        };
        for ignored in [
            "/repo/.aethyme/broker.db",
            "/repo/.aethyme/broker.db-wal",
            "/repo/.aethyme/broker.db-shm",
            "/repo/.aethyme/broker.db-journal",
            "/repo/.aethyme/gc.lock",
            "/repo/.aethyme/run/worktree-lifecycle.lock",
            "/repo/.aethyme/logs/command-metrics.jsonl",
            "/repo/.aethyme/locks/session-7.lock",
        ] {
            assert!(
                super::is_broker_state_file(&open("3u", ignored), state),
                "{ignored}"
            );
        }
        for kept in [
            "/repo/.aethyme/reviews/pr-7/code/src/lib.rs",
            "/repo/.aethyme/worktrees/task/file.rs",
            "/repo/.aethyme",
            "/repo/src/lib.rs",
        ] {
            assert!(
                !super::is_broker_state_file(&open("3u", kept), state),
                "{kept}"
            );
        }
        assert!(
            !super::is_broker_state_file(&open("cwd", "/repo/.aethyme/run"), state),
            "a working directory is never broker state"
        );
    }

    #[test]
    fn landed_retirement_requires_exact_delivery_cleanliness_and_a_gone_holder() {
        let (repository, _storage, mut broker) = fixture();
        let session = broker.start_worktree("landed retirement", None).unwrap();
        let checkout = Path::new(&session.worktree_path);
        let head = crate::git::GitRepo::discover(checkout)
            .unwrap()
            .head_commit()
            .unwrap();
        git(
            repository.path(),
            &["update-ref", "refs/remotes/origin/main", &head],
        );
        git(
            repository.path(),
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        assert!(!broker.landed_session_is_safe_to_retire(&session));
        broker
            .store()
            .record_session_representation(&crate::types::NewSessionRepresentation {
                session_id: session.id,
                session_head: head.clone(),
                representing_commit: Some(head.clone()),
                representing_ref: "refs/remotes/origin/main".into(),
                discovery: crate::types::RepresentationDiscovery::MergeTime,
                pr_number: None,
                paths_json: "[]".into(),
                evidence: "fixture landed".into(),
            })
            .unwrap();
        assert!(broker.landed_session_is_safe_to_retire(&session));
        broker.store().connection().execute(
            "INSERT INTO pull_request_session_links (repository, pr_number, session_id, linked_at, link_source) VALUES ('fixture', 1, ?1, 1, 'watch')",
            [session.id],
        ).unwrap();
        assert!(!broker.landed_session_is_safe_to_retire(&session));
        broker.store().connection().execute(
            "INSERT INTO pull_request_milestones (repository, pr_number, merged_at, first_seen_at, updated_at) VALUES ('fixture', 1, 1, 1, 1)",
            [],
        ).unwrap();
        assert!(broker.landed_session_is_safe_to_retire(&session));
        std::fs::write(checkout.join("untracked-user-work"), "keep").unwrap();
        assert!(!broker.landed_session_is_safe_to_retire(&session));
        std::fs::remove_file(checkout.join("untracked-user-work")).unwrap();
        let old = age_worktree_for_task_retirement(&mut broker, &session);
        let mut table = crate::session_holder::RecordedHolderProcessTable::default();
        let decision = old + 25 * 60 * 60 * 1_000;
        assert!(matches!(
            broker
                .try_close_landed_session(
                    session.id,
                    decision,
                    24 * 60 * 60 * 1_000,
                    &mut table,
                    true,
                    None
                )
                .unwrap(),
            AbandonedSessionCloseOutcome::LandedDeclined(LandedSessionDecline::HolderUnbound)
        ));
        let holder = task_lease_holder(i64::MAX);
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
        let mut table = crate::session_holder::RecordedHolderProcessTable::default();
        assert!(matches!(
            broker
                .try_close_landed_session(
                    session.id,
                    decision,
                    24 * 60 * 60 * 1_000,
                    &mut table,
                    true,
                    None
                )
                .unwrap(),
            AbandonedSessionCloseOutcome::Closed
        ));
        std::fs::write(checkout.join("later-work"), "later").unwrap();
        git(checkout, &["add", "later-work"]);
        git(checkout, &["commit", "-qm", "new session work"]);
        assert!(!broker.landed_session_is_safe_to_retire(&session));
    }

    fn task_lease_holder(pid: i64) -> crate::session_holder::AgentProcess {
        crate::session_holder::AgentProcess {
            pid,
            started: "Mon Jan 1 00:00:00 2024".into(),
            command: "fixture-agent --task-lease".into(),
        }
    }

    /// A session with one commit landed on the fixture's `origin` the way a
    /// merged pull request lands it.
    fn landed_by_pull_request(
        broker: &mut Broker,
        repository: &Path,
        label: &str,
        style: aethyme_testkit::MergeStyle,
    ) -> crate::Session {
        aethyme_testkit::ensure_origin(repository);
        let session = broker.start_worktree(label, None).unwrap();
        let checkout = Path::new(&session.worktree_path);
        std::fs::write(checkout.join("landed.txt"), format!("{label}\n")).unwrap();
        git(checkout, &["add", "landed.txt"]);
        git(checkout, &["commit", "-qm", label]);
        aethyme_testkit::land_as_pull_request(repository, &session.branch, style);
        if style == aethyme_testkit::MergeStyle::Squash {
            // "Delete branch on merge": only the default branch's content
            // proves the work landed.
            aethyme_testkit::delete_remote_branch(repository, &session.branch);
        }
        session
    }

    /// The agent process that held a landed session usually lives on, bound
    /// to later sessions. Once its task lease on this one has expired, the
    /// landed proof closes the session without the abandonment opt-in; while
    /// the lease is current the session is kept with a reason.
    /// The window between the second look and the close: a commit or a
    /// staged change keeps the session as changed, and a start reserving
    /// the checkout (as `start --reuse` does first) keeps it as in use. A
    /// second live row at the same path cannot exist: the database's unique
    /// live-path index refuses it while this row is open.
    #[cfg(unix)]
    #[test]
    fn a_change_after_the_second_look_keeps_the_session() {
        for case in ["commit", "stage", "reservation"] {
            let (repository, _storage, mut broker) = fixture();
            let session = landed_by_pull_request(
                &mut broker,
                repository.path(),
                "closed in the window",
                aethyme_testkit::MergeStyle::MergeCommit,
            );
            let old = age_worktree_for_task_retirement(&mut broker, &session);
            let holder = task_lease_holder(std::process::id() as i64);
            let binding_id = install_task_lease_binding(&mut broker, &session, &holder, old);
            let mut table = synthetic_holder_process_table(session.id, binding_id, &holder, true);
            table.install_process_use_snapshot_for_test(
                crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
            );
            let checkout = PathBuf::from(&session.worktree_path);
            let root = broker.main_root().to_path_buf();
            let branch = session.branch.clone();
            let base = GitRepo::discover(&checkout).unwrap().head_commit().unwrap();
            let held = std::rc::Rc::new(std::cell::RefCell::new(None));
            let held_in_window = std::rc::Rc::clone(&held);
            super::AFTER_SECOND_LOOK.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || match case {
                    "commit" => {
                        git(
                            &checkout,
                            &["commit", "--allow-empty", "-qm", "late commit"],
                        );
                    }
                    "stage" => {
                        std::fs::write(checkout.join("late.txt"), "late work\n").unwrap();
                        git(&checkout, &["add", "late.txt"]);
                    }
                    _ => {
                        *held_in_window.borrow_mut() =
                            Some(crate::start_reservation::hold_foreign_reservation(
                                &root,
                                "reuse-in-the-window",
                                &checkout,
                                &branch,
                                &base,
                            ));
                    }
                }));
            });

            let outcome = broker
                .try_close_landed_session(
                    session.id,
                    crate::clock::epoch_ms(),
                    24 * 60 * 60 * 1_000,
                    &mut table,
                    true,
                    None,
                )
                .unwrap();
            super::AFTER_SECOND_LOOK.with(|hook| *hook.borrow_mut() = None);
            drop(held);

            let expected = if case == "reservation" {
                AbandonedSessionCloseOutcome::OperationActive
            } else {
                AbandonedSessionCloseOutcome::Changed
            };
            assert_eq!(outcome, expected, "{case}");
            assert!(
                !broker
                    .store()
                    .session(session.id)
                    .unwrap()
                    .status
                    .is_closed(),
                "{case}: the session stays open"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn landed_session_outlives_a_live_holder_only_after_its_task_lease_expired() {
        for lease_current in [true, false] {
            let (repository, _storage, mut broker) = fixture();
            let session = landed_by_pull_request(
                &mut broker,
                repository.path(),
                "landed with a live holder",
                aethyme_testkit::MergeStyle::MergeCommit,
            );
            let old = age_worktree_for_task_retirement(&mut broker, &session);
            let holder = task_lease_holder(std::process::id() as i64);
            let bound_at = if lease_current {
                crate::clock::epoch_ms()
            } else {
                old
            };
            let binding_id = install_task_lease_binding(&mut broker, &session, &holder, bound_at);
            let mut table = synthetic_holder_process_table(session.id, binding_id, &holder, true);
            table.install_process_use_snapshot_for_test(
                crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
            );

            let outcome = broker
                .try_close_landed_session(
                    session.id,
                    crate::clock::epoch_ms(),
                    24 * 60 * 60 * 1_000,
                    &mut table,
                    true,
                    None,
                )
                .unwrap();

            let closed = broker
                .store()
                .session(session.id)
                .unwrap()
                .status
                .is_closed();
            if lease_current {
                assert_eq!(
                    outcome,
                    AbandonedSessionCloseOutcome::LandedDeclined(LandedSessionDecline::HolderAlive)
                );
                assert!(
                    !closed,
                    "a live holder with a current lease keeps the session"
                );
            } else {
                assert_eq!(outcome, AbandonedSessionCloseOutcome::Closed);
                assert!(closed);
            }
            assert!(
                Path::new(&session.worktree_path).exists(),
                "closing never removes the checkout itself"
            );
        }
    }

    /// One session's proof is bounded by its own budget inside a budgeted
    /// pass: past it the session is kept as `proof_timed_out` (the lane moves
    /// on), while a spent pass deadline is still `budget_exhausted` (the lane
    /// stops). An unbudgeted caller is not bounded per session. The budget
    /// is zero here, so no timing of the runner is involved.
    #[cfg(unix)]
    #[test]
    fn a_proof_past_its_session_budget_is_kept_as_timed_out() {
        let (repository, _storage, mut broker) = fixture();
        let session = landed_by_pull_request(
            &mut broker,
            repository.path(),
            "slow proof",
            aethyme_testkit::MergeStyle::Squash,
        );
        broker
            .store()
            .connection()
            .execute(
                "INSERT INTO pull_request_session_links (repository, pr_number, session_id, linked_at, link_source) VALUES ('fixture', 8, ?1, 1, 'watch')",
                [session.id],
            )
            .unwrap();
        broker
            .store()
            .connection()
            .execute(
                "INSERT INTO pull_request_milestones (repository, pr_number, merged_at, first_seen_at, updated_at) VALUES ('fixture', 8, 1, 1, 1)",
                [],
            )
            .unwrap();
        assert!(
            broker.landed_session_decline(&session, None).is_ok(),
            "the landing and the clean checkout prove"
        );

        let pass = std::time::Instant::now() + std::time::Duration::from_secs(3_600);
        let _budget =
            landed_proof_session_budget_for_test(Some(session.id), std::time::Duration::ZERO);
        assert_eq!(
            broker.landed_session_decline(&session, Some(pass)).err(),
            Some(LandedSessionDecline::ProofTimedOut),
            "a proof past its session budget is inconclusive and kept"
        );
        assert_eq!(
            broker
                .landed_session_decline(&session, Some(std::time::Instant::now()))
                .err(),
            Some(LandedSessionDecline::BudgetExhausted),
            "a spent pass deadline still stops the lane"
        );
        assert!(
            broker.landed_session_decline(&session, None).is_ok(),
            "an unbudgeted caller has no per-session bound"
        );
        assert!(!LandedSessionDecline::ProofTimedOut.allows_abandonment_fallback());
        assert_eq!(
            LandedSessionDecline::ProofTimedOut.code(),
            "proof_timed_out"
        );
        assert_eq!(
            LandedSessionDecline::ProofTimedOut.telemetry_name(),
            "landed_sessions_declined_proof_timed_out"
        );
    }

    /// A head the fetched default branch contains is landed by ancestry. The
    /// primary checkout is behind and tracks nothing here, so no delivery
    /// target holds the head and the content search would run over it.
    #[cfg(unix)]
    #[test]
    fn a_head_on_the_default_branch_is_landed_without_a_search() {
        let (repository, _storage, mut broker) = fixture();
        git(repository.path(), &["branch", "behind"]);
        let session = landed_by_pull_request(
            &mut broker,
            repository.path(),
            "merged by a merge commit",
            aethyme_testkit::MergeStyle::MergeCommit,
        );
        git(repository.path(), &["checkout", "-q", "--detach", "behind"]);
        let searches = crate::representation::test_landing_search_calls;
        let recorder = crate::phase_telemetry::Recorder::default();
        let _installed = crate::phase_telemetry::install(recorder.clone());

        let before = searches();
        let proof = broker.landed_session_decline(&session, None).unwrap();
        assert_eq!(searches(), before, "ancestry needs no content search");
        assert_eq!(proof.evidence, "ancestry");
        assert!(!proof.memoized);
        assert_eq!(
            recorder
                .totals()
                .1
                .get("landed_landing_search_skipped_on_default"),
            Some(&1)
        );

        // Work in the checkout still keeps the session.
        let checkout = Path::new(&session.worktree_path);
        std::fs::write(checkout.join("unsaved.txt"), "keep\n").unwrap();
        assert_eq!(
            broker.landed_session_decline(&session, None).err(),
            Some(LandedSessionDecline::WorktreeUnclean)
        );
        // So does a commit the default branch does not hold.
        git(checkout, &["add", "unsaved.txt"]);
        git(checkout, &["commit", "-qm", "after the merge"]);
        assert!(broker.landed_session_decline(&session, None).is_err());
    }

    /// A squash leaves only content behind. With a merged pull request on
    /// record the landing rule `finish` uses accepts it; a commit made after
    /// the squash is not on the default branch, and keeps the session.
    #[cfg(unix)]
    #[test]
    fn landed_decline_accepts_a_squash_but_not_a_follow_up_commit() {
        let (repository, _storage, mut broker) = fixture();
        let session = landed_by_pull_request(
            &mut broker,
            repository.path(),
            "squash landed",
            aethyme_testkit::MergeStyle::Squash,
        );
        assert_eq!(
            broker.landed_session_decline(&session, None).err(),
            Some(LandedSessionDecline::NoLandingEvidence),
            "without a merged pull request on record a squash is not searched for"
        );
        broker
            .store()
            .connection()
            .execute(
                "INSERT INTO pull_request_session_links (repository, pr_number, session_id, linked_at, link_source) VALUES ('fixture', 7, ?1, 1, 'watch')",
                [session.id],
            )
            .unwrap();
        broker
            .store()
            .connection()
            .execute(
                "INSERT INTO pull_request_milestones (repository, pr_number, merged_at, first_seen_at, updated_at) VALUES ('fixture', 7, 1, 1, 1)",
                [],
            )
            .unwrap();
        let proof = broker.landed_session_decline(&session, None).unwrap();
        let checkout_head = crate::git::GitRepo::discover(Path::new(&session.worktree_path))
            .unwrap()
            .head_commit()
            .unwrap();
        assert_eq!(
            proof.head, checkout_head,
            "the proof names the head it proved"
        );
        assert_eq!(
            broker
                .landed_session_decline(&session, Some(std::time::Instant::now()))
                .err(),
            Some(LandedSessionDecline::BudgetExhausted),
            "a spent pass deadline stops the proof instead of searching"
        );

        let checkout = Path::new(&session.worktree_path);
        std::fs::write(checkout.join("follow-up.txt"), "after the squash\n").unwrap();
        git(checkout, &["add", "follow-up.txt"]);
        git(checkout, &["commit", "-qm", "follow-up after the squash"]);
        assert_eq!(
            broker.landed_session_decline(&session, None).err(),
            Some(LandedSessionDecline::NotLanded)
        );
        // The unlanded head is remembered against the default-branch tip, so
        // the next lap does not search again until one of them moves.
        let head = crate::git::GitRepo::discover(checkout)
            .unwrap()
            .head_commit()
            .unwrap();
        let (_, tip) = broker.repo_handle().upstream_default().unwrap();
        assert_eq!(
            broker
                .store()
                .meta_get(&landed_search_memo_key(session.id))
                .unwrap(),
            Some(format!("{head} {tip}"))
        );
        assert_eq!(
            broker.landed_session_decline(&session, None).err(),
            Some(LandedSessionDecline::NotLanded)
        );
    }

    /// An agent's commit that lands between the proof and the close keeps
    /// the session open: HEAD and the worktree activity are read again
    /// immediately before the state transition.
    #[cfg(unix)]
    #[test]
    fn a_commit_between_the_landed_proof_and_the_close_keeps_the_session() {
        let (repository, _storage, mut broker) = fixture();
        let session = landed_by_pull_request(
            &mut broker,
            repository.path(),
            "committed during the close",
            aethyme_testkit::MergeStyle::MergeCommit,
        );
        age_worktree_for_task_retirement(&mut broker, &session);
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
        let worktree = PathBuf::from(&session.worktree_path);
        let mut table = crate::session_holder::RecordedHolderProcessTable::default();
        table.install_before_landed_close_for_test(Box::new(move || {
            std::fs::write(worktree.join("late.txt"), "late work\n").unwrap();
            git(&worktree, &["add", "late.txt"]);
            git(&worktree, &["commit", "-qm", "late work"]);
        }));
        // Every look of this checkout is answered as a timed-out one.
        crate::worktree_status_activity::remember_timeout(Path::new(&session.worktree_path));
        let recorder = crate::phase_telemetry::Recorder::default();

        let outcome = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker
                .try_close_landed_session(
                    session.id,
                    crate::clock::epoch_ms(),
                    24 * 60 * 60 * 1_000,
                    &mut table,
                    true,
                    None,
                )
                .unwrap()
        };
        // The looks, what decided the last one and how the judgement whose
        // first look timed out ended. Mutations caught: a look left untimed,
        // the timeout flag not carried, the lane left out of the ending, the
        // last look judged although HEAD differs.
        let attached = recorder.attachments();
        for name in ["worktree_activity_look", "worktree_activity_look_timed_out"] {
            let looks = attached[name].as_object().unwrap();
            assert_eq!(
                looks.keys().collect::<Vec<_>>(),
                ["landed_claimed", "landed_close", "landed_first"],
                "{name}"
            );
        }
        assert!(
            attached
                .get("worktree_activity_index_head_decides")
                .is_none_or(|looks| looks.get("landed_close").is_none())
        );
        assert_eq!(
            attached["worktree_activity_after_first_look_timed_out"]["landed.landed_sessions_declined_moved_before_close"]
                ["count"],
            1
        );
        assert_eq!(
            attached["landed_proof_worktree_clean_by_probe"]["no_probe"]["count"],
            1
        );

        assert_eq!(
            outcome,
            AbandonedSessionCloseOutcome::LandedDeclined(LandedSessionDecline::MovedBeforeClose)
        );
        assert!(
            !broker
                .store()
                .session(session.id)
                .unwrap()
                .status
                .is_closed()
        );
    }

    /// A tool call after the cheap keeps read the hook keeps the session: the
    /// verdict after the probe reads it again. Mutation caught: the early
    /// value reused (the look under the claim does not read the hook, so the
    /// session would close).
    #[cfg(unix)]
    #[test]
    fn a_hook_touched_during_the_probe_keeps_the_session() {
        let (repository, _storage, mut broker) = fixture();
        let session = landed_by_pull_request(
            &mut broker,
            repository.path(),
            "tool call during the probe",
            aethyme_testkit::MergeStyle::MergeCommit,
        );
        age_worktree_for_task_retirement(&mut broker, &session);
        broker
            .store()
            .append_event(
                crate::events::SESSION_HOLDER_BOUND,
                Some(session.id),
                Some(&crate::events::session_holder_bound_payload(
                    &task_lease_holder(i64::MAX),
                    "fixture",
                    None,
                )),
            )
            .unwrap();
        let root = broker.main_root().to_path_buf();
        let session_id = session.id;
        super::BEFORE_ACTIVITY_PROBE.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                crate::agent_hook::record_hook_activity(&root, session_id);
            }));
        });
        let mut close = || {
            let mut table = crate::session_holder::RecordedHolderProcessTable::default();
            broker
                .try_close_landed_session(
                    session_id,
                    crate::clock::epoch_ms(),
                    24 * 60 * 60 * 1_000,
                    &mut table,
                    true,
                    None,
                )
                .unwrap()
        };
        let touched = close();
        super::BEFORE_ACTIVITY_PROBE.with(|hook| *hook.borrow_mut() = None);
        assert_eq!(touched, AbandonedSessionCloseOutcome::NotDue);
        // Without the tool call the same session closes.
        std::fs::remove_file(
            repository
                .path()
                .join(format!(".git/aethyme/hook-activity-{session_id}.json")),
        )
        .unwrap();
        assert_eq!(close(), AbandonedSessionCloseOutcome::Closed);
    }

    #[test]
    fn landing_search_memo_misses_name_their_cause() {
        use super::landed_search_memo_miss_counter as counter;
        assert_eq!(counter(None, "h", "t"), "landed_search_memo_miss_no_record");
        assert_eq!(
            counter(Some("old t"), "h", "t"),
            "landed_search_memo_miss_head_changed"
        );
        assert_eq!(
            counter(Some("h old"), "h", "t"),
            "landed_search_memo_miss_tip_changed"
        );
        assert_eq!(
            counter(Some("h t"), "h", "t"),
            "landed_search_memo_miss_other"
        );
    }

    /// What the file read of `no_session_commits` may answer: only a HEAD
    /// that is the diff base, not recorded as landed, with no merged pull
    /// request.
    #[cfg(unix)]
    #[test]
    fn no_session_commits_is_read_from_files_only_when_certain() {
        let (_repository, _storage, mut broker) = fixture();
        let session = broker.start_worktree("no commits", None).unwrap();
        let checkout = PathBuf::from(&session.worktree_path);
        let base = session.diff_base.clone().unwrap();
        assert!(broker.has_no_session_commits_by_files(&session));
        git(&checkout, &["pack-refs", "--all"]);
        assert!(broker.has_no_session_commits_by_files(&session));
        git(&checkout, &["checkout", "-q", "--detach"]);
        assert!(broker.has_no_session_commits_by_files(&session));

        git(
            &checkout,
            &["commit", "--allow-empty", "-qm", "detached work"],
        );
        assert!(!broker.has_no_session_commits_by_files(&session));
        git(&checkout, &["checkout", "-q", "-B", &session.branch]);
        git(&checkout, &["pack-refs", "--all"]);
        assert!(!broker.has_no_session_commits_by_files(&session));
        git(&checkout, &["reset", "-q", "--hard", &base]);
        assert!(broker.has_no_session_commits_by_files(&session));

        let head = crate::git::checked_worktree_git_dir(&checkout)
            .unwrap()
            .unwrap()
            .join("HEAD");
        let readable = std::fs::read(&head).unwrap();
        std::fs::write(&head, "not a head\n").unwrap();
        assert!(!broker.has_no_session_commits_by_files(&session));
        std::fs::remove_file(&head).unwrap();
        assert!(!broker.has_no_session_commits_by_files(&session));
        std::fs::write(&head, readable).unwrap();
        assert!(broker.has_no_session_commits_by_files(&session));

        let connection = broker.store().connection();
        connection.execute(
            "INSERT INTO pull_request_session_links (repository, pr_number, session_id, linked_at, link_source) VALUES ('fixture', 1, ?1, 1, 'watch')",
            [session.id],
        ).unwrap();
        connection.execute(
            "INSERT INTO pull_request_milestones (repository, pr_number, merged_at, first_seen_at, updated_at) VALUES ('fixture', 1, 1, 1, 1)",
            [],
        ).unwrap();
        assert!(!broker.has_no_session_commits_by_files(&session));
        broker
            .store()
            .connection()
            .execute("DELETE FROM pull_request_session_links", [])
            .unwrap();
        assert!(broker.has_no_session_commits_by_files(&session));
        broker
            .store()
            .record_session_representation(&crate::types::NewSessionRepresentation {
                session_id: session.id,
                session_head: base.clone(),
                representing_commit: Some(base),
                representing_ref: "refs/remotes/origin/main".into(),
                discovery: crate::types::RepresentationDiscovery::MergeTime,
                pr_number: None,
                paths_json: "[]".into(),
                evidence: "fixture landed".into(),
            })
            .unwrap();
        assert!(!broker.has_no_session_commits_by_files(&session));
    }

    /// The landed lane counts a live holder sitting in the worktree as use,
    /// while the same holder's other landed session, whose worktree it is not
    /// in, still closes.
    #[cfg(unix)]
    #[test]
    fn a_live_holder_working_in_the_worktree_keeps_only_that_landed_session() {
        let (repository, _storage, mut broker) = fixture();
        let occupied = landed_by_pull_request(
            &mut broker,
            repository.path(),
            "holder works here",
            aethyme_testkit::MergeStyle::MergeCommit,
        );
        let elsewhere = landed_by_pull_request(
            &mut broker,
            repository.path(),
            "holder moved on",
            aethyme_testkit::MergeStyle::MergeCommit,
        );
        let holder = task_lease_holder(std::process::id() as i64);
        let occupied_root = std::fs::canonicalize(&occupied.worktree_path).unwrap();
        for (session, expected) in [
            (&elsewhere, AbandonedSessionCloseOutcome::Closed),
            (&occupied, AbandonedSessionCloseOutcome::OperationActive),
        ] {
            let old = age_worktree_for_task_retirement(&mut broker, session);
            let binding_id = install_task_lease_binding(&mut broker, session, &holder, old);
            let mut table = synthetic_holder_process_table(session.id, binding_id, &holder, true);
            table.install_process_use_snapshot_for_test(
                crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                    pid: std::process::id(),
                    command: "fixture-agent".into(),
                    descriptor: "cwd".into(),
                    file_type: Some("DIR".into()),
                    path: occupied_root.clone(),
                }]),
            );
            let outcome = broker
                .try_close_landed_session(
                    session.id,
                    crate::clock::epoch_ms(),
                    24 * 60 * 60 * 1_000,
                    &mut table,
                    true,
                    None,
                )
                .unwrap();
            assert_eq!(outcome, expected, "{:?}", session.task);
        }
        assert_eq!(
            crate::broker::LandedSessionDecline::from_outcome(
                AbandonedSessionCloseOutcome::OperationActive
            ),
            Some(LandedSessionDecline::OperationActive),
            "the kept session is counted as operation_active"
        );
    }

    fn install_task_lease_binding(
        broker: &mut Broker,
        session: &crate::Session,
        holder: &crate::session_holder::AgentProcess,
        ts: i64,
    ) -> i64 {
        broker
            .store()
            .append_event(
                crate::events::SESSION_HOLDER_BOUND,
                Some(session.id),
                Some(&crate::events::session_holder_task_lease_bound_payload(
                    holder,
                    "task_lease_enabled",
                    None,
                )),
            )
            .unwrap();
        let event = broker
            .store()
            .latest_session_holder_event(session.id)
            .unwrap()
            .unwrap();
        broker
            .store()
            .connection()
            .execute(
                "UPDATE events SET ts = ?1 WHERE id = ?2",
                rusqlite::params![ts, event.id],
            )
            .unwrap();
        event.id
    }

    fn synthetic_holder_process_table(
        session_id: i64,
        event_id: i64,
        holder: &crate::session_holder::AgentProcess,
        alive: bool,
    ) -> crate::session_holder::RecordedHolderProcessTable {
        let rows = if alive {
            format!("{} 1 {} {}\n", holder.pid, holder.started, holder.command)
        } else {
            String::new()
        };
        let mut table = crate::session_holder::RecordedHolderProcessTable::default();
        table.install_holder_process_table_for_test(
            session_id,
            event_id,
            crate::session_holder::ProcessTable::parse(&rows),
        );
        table
    }

    #[cfg(unix)]
    #[test]
    fn expired_opted_in_live_holder_can_close_metadata_without_holder_gone() {
        let (repository, _storage, mut broker) = fixture();
        std::fs::write(
            repository.path().join(".aethyme/broker.toml"),
            "[retention]\nexpire_abandoned_task_leases = true\nsession_abandoned_after_hours = 72\n",
        )
        .unwrap();
        let session = broker
            .start_worktree("expired live task holder", None)
            .unwrap();
        broker
            .store()
            .claim_lease(session.id, "tracked.txt", None)
            .unwrap();
        let old = age_worktree_for_task_retirement(&mut broker, &session);
        let holder = task_lease_holder(std::process::id() as i64);
        let binding_id = install_task_lease_binding(&mut broker, &session, &holder, old);
        let mut process_table =
            synthetic_holder_process_table(session.id, binding_id, &holder, true);
        process_table.install_process_use_snapshot_for_test(
            crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
        );

        let outcome = broker
            .try_close_abandoned_session(
                session.id,
                crate::clock::epoch_ms(),
                72 * 60 * 60 * 1_000,
                &mut process_table,
                true,
                None,
            )
            .unwrap();

        assert_eq!(outcome, AbandonedSessionCloseOutcome::Closed);
        assert!(
            broker
                .store()
                .session(session.id)
                .unwrap()
                .status
                .is_closed()
        );
        assert!(
            broker
                .store()
                .latest_session_holder_gone_event(session.id)
                .unwrap()
                .is_none(),
            "task-lease expiry never fabricates holder-gone evidence"
        );
        assert!(
            broker
                .store()
                .active_leases()
                .unwrap()
                .iter()
                .all(|lease| lease.session_id != session.id),
            "typed task-lease expiry releases the session's explicit and implicit leases"
        );
        assert!(Path::new(&session.worktree_path).exists());
    }

    /// A marker saved before a device renumber keeps the session open, but
    /// reports why (instead of reading as live work) so the user can act.
    #[cfg(unix)]
    #[test]
    fn a_renumbered_legacy_artifact_marker_defers_close_distinctly() {
        let (_repository, _storage, mut broker) = fixture();
        let session = broker
            .start_worktree("renumbered marker task", None)
            .unwrap();
        let old = age_worktree_for_task_retirement(&mut broker, &session);
        let holder = task_lease_holder(i64::MAX);
        let binding_id = install_task_lease_binding(&mut broker, &session, &holder, old);
        crate::file_lock::artifact_use::write_renumbered_legacy_marker_for_test(
            broker.main_root(),
            Path::new(&session.worktree_path),
            session.id,
        )
        .unwrap();
        let mut process_table =
            synthetic_holder_process_table(session.id, binding_id, &holder, false);

        let outcome = broker
            .try_close_abandoned_session(
                session.id,
                crate::clock::epoch_ms(),
                72 * 60 * 60 * 1_000,
                &mut process_table,
                true,
                None,
            )
            .unwrap();

        assert_eq!(
            outcome,
            AbandonedSessionCloseOutcome::LegacyArtifactMarkers(1)
        );
        assert_eq!(
            LandedSessionDecline::from_outcome(outcome),
            Some(LandedSessionDecline::OperationUnknown)
        );
    }

    #[cfg(unix)]
    #[test]
    fn finite_binding_with_orphan_artifact_marker_defers_close() {
        let (_repository, _storage, mut broker) = fixture();
        let session = broker.start_worktree("orphan task child", None).unwrap();
        let old = age_worktree_for_task_retirement(&mut broker, &session);
        let holder = task_lease_holder(i64::MAX);
        let binding_id = install_task_lease_binding(&mut broker, &session, &holder, old);
        let worktree = Path::new(&session.worktree_path);
        let mut producer = match crate::file_lock::artifact_use::begin_artifact_use(
            broker.main_root(),
            worktree,
            session.id,
            "retirement-test-child",
        )
        .unwrap()
        {
            crate::file_lock::artifact_use::ArtifactUseAdmission::Admitted(producer) => producer,
            crate::file_lock::artifact_use::ArtifactUseAdmission::ProtocolUnavailable => {
                panic!("Unix task-lease closure requires artifact-use support")
            }
        };
        let mut process_table =
            synthetic_holder_process_table(session.id, binding_id, &holder, false);

        let outcome = broker
            .try_close_abandoned_session(
                session.id,
                crate::clock::epoch_ms(),
                72 * 60 * 60 * 1_000,
                &mut process_table,
                true,
                None,
            )
            .unwrap();
        producer.finish_not_started().unwrap();

        assert_eq!(outcome, AbandonedSessionCloseOutcome::OperationActive);
        assert!(
            !broker
                .store()
                .session(session.id)
                .unwrap()
                .status
                .is_closed()
        );
    }

    #[cfg(unix)]
    #[test]
    fn finite_binding_with_in_progress_preparation_defers_close() {
        let (repository, _storage, mut broker) = fixture();
        let session = broker
            .start_worktree("active preparation witness", None)
            .unwrap();
        let prepare_config = "schema_version = 1\n\n[[steps]]\nname = \"deps\"\ncommand = [\"sh\", \"-c\", \"true\"]\ninputs = []\noutputs = [\"out/\"]\ncache = \"repository_shared\"\nrequired_for_hooks = false\n";
        std::fs::create_dir_all(Path::new(&session.worktree_path).join(".aethyme")).unwrap();
        std::fs::write(
            Path::new(&session.worktree_path).join(".aethyme/prepare.toml"),
            prepare_config,
        )
        .unwrap();
        let preparation_dir = repository.path().join(".aethyme/run/preparation");
        std::fs::create_dir_all(&preparation_dir).unwrap();
        std::fs::write(
            preparation_dir.join(format!("session-{}.json", session.id)),
            serde_json::json!({
                "schema_version": 1,
                "session_id": session.id,
                "state": "in_progress",
                "digest": "fixture-digest",
                "source_digest": "fixture-source",
                "started_at": crate::clock::epoch_ms(),
                "completed_at": null,
                "failed_step": null,
                "exit_code": null,
                "host_lease_id": null,
                "host_lease_generation": null,
            })
            .to_string(),
        )
        .unwrap();
        let old = age_worktree_for_task_retirement(&mut broker, &session);
        let holder = task_lease_holder(i64::MAX);
        install_task_lease_binding(&mut broker, &session, &holder, old);
        let mut process_table = crate::session_holder::RecordedHolderProcessTable::default();
        process_table.install_process_use_snapshot_for_test(
            crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
        );

        let outcome = broker
            .try_close_abandoned_session(
                session.id,
                crate::clock::epoch_ms(),
                72 * 60 * 60 * 1_000,
                &mut process_table,
                true,
                None,
            )
            .unwrap();

        assert_eq!(outcome, AbandonedSessionCloseOutcome::OperationActive);
        assert!(
            !broker
                .store()
                .session(session.id)
                .unwrap()
                .status
                .is_closed()
        );
    }

    #[cfg(unix)]
    #[test]
    fn finite_binding_with_incomplete_process_inventory_defers_close() {
        let (_repository, _storage, mut broker) = fixture();
        let session = broker.start_worktree("unknown process use", None).unwrap();
        let old = age_worktree_for_task_retirement(&mut broker, &session);
        let holder = task_lease_holder(i64::MAX);
        let binding_id = install_task_lease_binding(&mut broker, &session, &holder, old);
        let mut process_table =
            synthetic_holder_process_table(session.id, binding_id, &holder, false);
        process_table.install_process_use_snapshot_for_test(
            crate::reclaim::OpenFileSnapshot::Incomplete {
                reason: "fixture lsof was truncated".into(),
                observed: Vec::new(),
            },
        );

        let outcome = broker
            .try_close_abandoned_session(
                session.id,
                crate::clock::epoch_ms(),
                72 * 60 * 60 * 1_000,
                &mut process_table,
                true,
                None,
            )
            .unwrap();

        assert_eq!(
            outcome,
            AbandonedSessionCloseOutcome::OperationEvidenceUnavailable
        );
        assert!(
            !broker
                .store()
                .session(session.id)
                .unwrap()
                .status
                .is_closed()
        );
    }

    #[cfg(unix)]
    #[test]
    fn session_operation_guard_busy_defers_abandoned_close() {
        let (_repository, _storage, mut broker) = fixture();
        let session = broker
            .start_worktree("operation guard blocker", None)
            .unwrap();
        age_worktree_for_task_retirement(&mut broker, &session);
        let shared = crate::file_lock::try_acquire_session_operation_guard(
            broker.main_root(),
            session.id,
            crate::file_lock::SessionOperationLockMode::Shared,
        )
        .unwrap()
        .expect("admitted operation holds the shared side");
        let mut process_table = crate::session_holder::RecordedHolderProcessTable::default();

        let outcome = broker
            .try_close_abandoned_session(
                session.id,
                crate::clock::epoch_ms(),
                72 * 60 * 60 * 1_000,
                &mut process_table,
                true,
                None,
            )
            .unwrap();
        drop(shared);

        assert_eq!(outcome, AbandonedSessionCloseOutcome::OperationGuardBusy);
        assert!(
            !broker
                .store()
                .session(session.id)
                .unwrap()
                .status
                .is_closed()
        );
    }

    #[test]
    fn abandoned_shared_holder_explicit_lease_closes_only_after_recorded_grace() {
        for grace_elapsed in [false, true] {
            let (_repository, _storage, mut broker) = fixture();
            let session = broker
                .start_worktree("abandoned shared lease", None)
                .unwrap();
            let sentinel = Path::new(&session.worktree_path).join("unique-work.txt");
            std::fs::write(&sentinel, b"preserve this uncommitted work\n").unwrap();
            let holder = crate::session_holder::AgentProcess {
                pid: i32::MAX as i64,
                started: "Fri Oct 23 08:42:41 2026".into(),
                command: "/opt/codex app-server --listen local".into(),
            };
            broker
                .store
                .append_event(
                    crate::events::SESSION_HOLDER_BOUND,
                    Some(session.id),
                    Some(&crate::events::session_holder_bound_payload(
                        &holder,
                        "registered",
                        None,
                    )),
                )
                .unwrap();
            broker
                .store
                .claim_lease(session.id, "tracked.txt", None)
                .unwrap();
            broker
                .store
                .append_event(
                    crate::events::SESSION_HOLDER_GONE,
                    Some(session.id),
                    Some(&crate::events::session_holder_gone_payload(&holder)),
                )
                .unwrap();
            let decision = crate::clock::epoch_ms() + 3 * 24 * 60 * 60 * 1000;
            let policy = crate::lease_liveness::LeaseLivenessPolicy::load(broker.main_root());
            let since = if grace_elapsed {
                decision - policy.stale_grace_ms - 1
            } else {
                decision
            };
            broker.store.connection().execute(
                "UPDATE events SET ts = ?1 WHERE id = (SELECT MAX(id) FROM events WHERE session_id = ?2 AND kind = ?3)",
                rusqlite::params![since, session.id, crate::events::SESSION_HOLDER_GONE],
            ).unwrap();
            let mut table = crate::session_holder::RecordedHolderProcessTable::default();
            let outcome = broker
                .try_close_abandoned_session(session.id, decision, 60_000, &mut table, true, None)
                .unwrap();
            assert_eq!(
                outcome,
                if grace_elapsed {
                    AbandonedSessionCloseOutcome::Closed
                } else {
                    AbandonedSessionCloseOutcome::LeaseHeld
                }
            );
            assert_eq!(
                broker.store.session(session.id).unwrap().status.is_closed(),
                grace_elapsed
            );
            assert!(
                Path::new(&session.worktree_path).exists(),
                "closure preserves checkout content"
            );
            assert_eq!(
                std::fs::read(&sentinel).unwrap(),
                b"preserve this uncommitted work\n"
            );
            assert!(
                broker
                    .store
                    .session_leases(session.id)
                    .unwrap()
                    .iter()
                    .all(|lease| lease.released_at.is_some() == grace_elapsed)
            );
        }
    }

    /// A landed-lane session fixture for the pre-check tests: landed, aged,
    /// bound to a plain holder that is gone (its absence already recorded),
    /// optionally holding an explicit claim.
    #[cfg(unix)]
    #[derive(Clone, Copy, PartialEq)]
    enum PrecheckHolder {
        GoneRecorded,
        GoneUnrecorded,
        AliveMovedOn,
    }

    #[cfg(unix)]
    fn precheck_session(
        broker: &mut Broker,
        repository: &Path,
        label: &str,
        explicit_claim: bool,
        task_lease: bool,
    ) -> (
        crate::Session,
        crate::session_holder::RecordedHolderProcessTable,
    ) {
        precheck_session_with(
            broker,
            repository,
            label,
            explicit_claim,
            task_lease,
            PrecheckHolder::GoneRecorded,
        )
    }

    #[cfg(unix)]
    fn precheck_session_with(
        broker: &mut Broker,
        repository: &Path,
        label: &str,
        explicit_claim: bool,
        task_lease: bool,
        state: PrecheckHolder,
    ) -> (
        crate::Session,
        crate::session_holder::RecordedHolderProcessTable,
    ) {
        let session = landed_by_pull_request(
            broker,
            repository,
            label,
            aethyme_testkit::MergeStyle::MergeCommit,
        );
        if explicit_claim {
            broker
                .store()
                .claim_lease(session.id, "tracked.txt", None)
                .unwrap();
        }
        let old = age_worktree_for_task_retirement(broker, &session);
        let holder = task_lease_holder(std::process::id() as i64);
        let binding_id = if task_lease {
            install_task_lease_binding(broker, &session, &holder, old)
        } else {
            broker
                .store()
                .append_event(
                    crate::events::SESSION_HOLDER_BOUND,
                    Some(session.id),
                    Some(&crate::events::session_holder_bound_payload(
                        &holder,
                        "registered",
                        None,
                    )),
                )
                .unwrap();
            broker
                .store()
                .latest_session_holder_event(session.id)
                .unwrap()
                .unwrap()
                .id
        };
        if state == PrecheckHolder::GoneRecorded {
            broker
                .store()
                .append_event(
                    crate::events::SESSION_HOLDER_GONE,
                    Some(session.id),
                    Some(&crate::events::session_holder_gone_payload(&holder)),
                )
                .unwrap();
        }
        if state == PrecheckHolder::AliveMovedOn {
            // The same process is bound to a newer session afterwards.
            let other = broker
                .start_worktree(&format!("{label} (newer)"), None)
                .unwrap();
            broker
                .store()
                .append_event(
                    crate::events::SESSION_HOLDER_BOUND,
                    Some(other.id),
                    Some(&crate::events::session_holder_bound_payload(
                        &holder,
                        "registered",
                        None,
                    )),
                )
                .unwrap();
        }
        let mut table = synthetic_holder_process_table(
            session.id,
            binding_id,
            &holder,
            state == PrecheckHolder::AliveMovedOn,
        );
        table.install_process_use_snapshot_for_test(crate::reclaim::OpenFileSnapshot::Complete(
            Vec::new(),
        ));
        (session, table)
    }

    /// One landed judgement under a telemetry recorder: the outcome and the
    /// recorded counts.
    #[cfg(unix)]
    fn precheck_judgement(
        broker: &mut Broker,
        session: &crate::Session,
        table: &mut crate::session_holder::RecordedHolderProcessTable,
    ) -> (
        AbandonedSessionCloseOutcome,
        std::collections::BTreeMap<String, u64>,
    ) {
        let recorder = crate::phase_telemetry::Recorder::default();
        let outcome = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker
                .try_close_landed_session(
                    session.id,
                    crate::clock::epoch_ms(),
                    24 * 60 * 60 * 1_000,
                    table,
                    true,
                    None,
                )
                .unwrap()
        };
        let (_, counts) = recorder.totals();
        (
            outcome,
            counts
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        )
    }

    /// A held explicit claim of a holder already recorded gone declines as
    /// `lease_held` before any Git runs: no first look, no landing proof.
    #[cfg(unix)]
    #[test]
    fn the_landed_precheck_declines_a_leased_session_without_git() {
        let (repository, _storage, mut broker) = fixture();
        let (session, mut table) = precheck_session(
            &mut broker,
            repository.path(),
            "leased and landed",
            true,
            false,
        );
        let (outcome, counts) = precheck_judgement(&mut broker, &session, &mut table);
        assert_eq!(
            outcome,
            AbandonedSessionCloseOutcome::LeaseHeld,
            "{counts:?}"
        );
        assert_eq!(
            counts.get("landed_precheck_declined_lease_held"),
            Some(&1),
            "{counts:?}"
        );
        assert!(!counts.contains_key("subprocess_git"), "{counts:?}");
        assert!(!counts.contains_key("landed_proof"), "{counts:?}");
        assert!(
            !broker
                .store()
                .session(session.id)
                .unwrap()
                .status
                .is_closed(),
            "the pre-check only ever keeps a session"
        );
    }

    /// A running coordinated operation (or one whose state cannot be read)
    /// declines as `operation_active` (`operation_unknown`) before any Git
    /// runs, where the judgement would ask the same question.
    #[cfg(unix)]
    #[test]
    fn the_landed_precheck_declines_an_active_operation_without_git() {
        for unreadable in [false, true] {
            let (repository, _storage, mut broker) = fixture();
            let (session, mut table) = precheck_session(
                &mut broker,
                repository.path(),
                "operation in flight",
                false,
                true,
            );
            if unreadable {
                broker
                    .store()
                    .connection()
                    .execute("DROP TABLE coordinated_operations", [])
                    .unwrap();
            } else {
                broker
                    .store()
                    .connection()
                    .execute(
                        "INSERT INTO coordinated_operations (session_id, provider, repository, \
                         scope, effect, status, command_json, pid, created_at, updated_at) \
                         VALUES (?1, 'git', 'fixture', 'scope', 'write', 'running', '[]', 1, 1, 1)",
                        [session.id],
                    )
                    .unwrap();
            }
            let (outcome, counts) = precheck_judgement(&mut broker, &session, &mut table);
            let (expected, counter, absent) = if unreadable {
                (
                    AbandonedSessionCloseOutcome::OperationEvidenceUnavailable,
                    "landed_precheck_declined_operation_unknown",
                    "landed_precheck_declined_operation_active",
                )
            } else {
                (
                    AbandonedSessionCloseOutcome::OperationActive,
                    "landed_precheck_declined_operation_active",
                    "landed_precheck_declined_operation_unknown",
                )
            };
            assert_eq!(outcome, expected, "{counts:?}");
            assert_eq!(counts.get(counter), Some(&1), "{counts:?}");
            assert!(!counts.contains_key(absent), "{counts:?}");
            assert!(!counts.contains_key("subprocess_git"), "{counts:?}");
            assert!(!counts.contains_key("landed_proof"), "{counts:?}");
        }
    }

    /// A holder gone with no gone event recorded yet is not decided by the
    /// pre-check: the full judgement records the event, which starts the
    /// stale grace. A pre-check that declined it would never write it.
    #[cfg(unix)]
    #[test]
    fn the_landed_precheck_leaves_an_unrecorded_gone_holder_to_the_full_judgement() {
        let (repository, _storage, mut broker) = fixture();
        let (session, mut table) = precheck_session_with(
            &mut broker,
            repository.path(),
            "gone and unrecorded",
            true,
            false,
            PrecheckHolder::GoneUnrecorded,
        );
        assert!(
            broker
                .store()
                .latest_session_holder_gone_event(session.id)
                .unwrap()
                .is_none()
        );
        let (outcome, counts) = precheck_judgement(&mut broker, &session, &mut table);
        for declined in [
            "landed_precheck_declined_lease_held",
            "landed_precheck_declined_operation_active",
            "landed_precheck_declined_operation_unknown",
        ] {
            assert!(!counts.contains_key(declined), "{declined}: {counts:?}");
        }
        assert!(
            broker
                .store()
                .latest_session_holder_gone_event(session.id)
                .unwrap()
                .is_some(),
            "the full judgement recorded the gone holder: {outcome:?} {counts:?}"
        );
        assert_eq!(
            outcome,
            AbandonedSessionCloseOutcome::LeaseHeld,
            "{counts:?}"
        );
    }

    /// A live holder that moved on to a newer session, with an unexpired task
    /// lease, is decided by the pre-check; with an expired task lease it is
    /// assessed on another basis and falls through to the full judgement.
    #[cfg(unix)]
    #[test]
    fn the_landed_precheck_decides_a_moved_on_live_holder_only_without_an_expired_task_lease() {
        for expired in [false, true] {
            let (repository, _storage, mut broker) = fixture();
            let (session, mut table) = precheck_session_with(
                &mut broker,
                repository.path(),
                "alive and moved on",
                true,
                expired,
                PrecheckHolder::AliveMovedOn,
            );
            let (_, counts) = precheck_judgement(&mut broker, &session, &mut table);
            assert_eq!(
                counts.get("landed_precheck_declined_lease_held").copied(),
                if expired { None } else { Some(1) },
                "expired={expired}: {counts:?}"
            );
            if !expired {
                assert!(!counts.contains_key("subprocess_git"), "{counts:?}");
            }
        }
    }

    /// Age every binding of the holder to another session by `minutes`, as
    /// if it had moved on that long ago.
    #[cfg(unix)]
    fn age_moved_on_binding(broker: &mut Broker, session: &crate::Session, minutes: i64) {
        broker
            .store()
            .connection()
            .execute(
                "UPDATE events SET ts = ts - ?1 WHERE kind = ?2 AND session_id <> ?3",
                rusqlite::params![
                    minutes * 60_000,
                    crate::events::SESSION_HOLDER_BOUND,
                    session.id
                ],
            )
            .unwrap();
    }

    /// A live holder that moved on holds its explicit claim only through the
    /// stale grace counted from the binding elsewhere: before it the landed
    /// pre-check keeps the session, after it the session closes through the
    /// full judgement and the claim is released. A holder that binds back to
    /// the session holds it again.
    #[cfg(unix)]
    #[test]
    fn a_moved_on_live_holders_claim_stops_keeping_a_landed_session_after_the_stale_grace() {
        let grace_minutes =
            crate::lease_liveness::LeaseLivenessPolicy::default().stale_grace_ms / 60_000 + 1;
        // Before the grace: kept by the claim, decided by the pre-check.
        let (repository, _storage, mut broker) = fixture();
        let (session, mut table) = precheck_session_with(
            &mut broker,
            repository.path(),
            "moved on, inside the grace",
            true,
            false,
            PrecheckHolder::AliveMovedOn,
        );
        let (outcome, counts) = precheck_judgement(&mut broker, &session, &mut table);
        assert_eq!(
            outcome,
            AbandonedSessionCloseOutcome::LeaseHeld,
            "{counts:?}"
        );
        assert_eq!(
            counts.get("landed_precheck_declined_lease_held"),
            Some(&1),
            "{counts:?}"
        );
        assert!(
            !counts.contains_key("lease_claim_ignored_holder_moved_on"),
            "{counts:?}"
        );

        // Past the grace: the claim no longer keeps it.
        let (repository, _storage, mut broker) = fixture();
        let (session, mut table) = precheck_session_with(
            &mut broker,
            repository.path(),
            "moved on, past the grace",
            true,
            false,
            PrecheckHolder::AliveMovedOn,
        );
        age_moved_on_binding(&mut broker, &session, grace_minutes);
        let (outcome, counts) = precheck_judgement(&mut broker, &session, &mut table);
        assert_eq!(outcome, AbandonedSessionCloseOutcome::Closed, "{counts:?}");
        assert!(
            !counts.contains_key("landed_precheck_declined_lease_held"),
            "{counts:?}"
        );
        assert!(
            counts
                .get("lease_claim_ignored_holder_moved_on")
                .is_some_and(|count| *count >= 1),
            "{counts:?}"
        );
        assert!(
            broker
                .store()
                .session_leases(session.id)
                .unwrap()
                .iter()
                .all(|lease| lease.released_at.is_some()),
            "the close releases the claim"
        );

        // Past the grace, but the holder bound back to this session.
        let (repository, _storage, mut broker) = fixture();
        let (session, _) = precheck_session_with(
            &mut broker,
            repository.path(),
            "moved on, then back",
            true,
            false,
            PrecheckHolder::AliveMovedOn,
        );
        age_moved_on_binding(&mut broker, &session, grace_minutes);
        let holder = task_lease_holder(std::process::id() as i64);
        broker
            .store()
            .append_event(
                crate::events::SESSION_HOLDER_BOUND,
                Some(session.id),
                Some(&crate::events::session_holder_bound_payload(
                    &holder,
                    "registered",
                    None,
                )),
            )
            .unwrap();
        let rebound = broker
            .store()
            .latest_session_holder_event(session.id)
            .unwrap()
            .unwrap()
            .id;
        let mut table = synthetic_holder_process_table(session.id, rebound, &holder, true);
        table.install_process_use_snapshot_for_test(crate::reclaim::OpenFileSnapshot::Complete(
            Vec::new(),
        ));
        let (outcome, counts) = precheck_judgement(&mut broker, &session, &mut table);
        assert_ne!(outcome, AbandonedSessionCloseOutcome::Closed, "{counts:?}");
        assert!(
            !counts.contains_key("lease_claim_ignored_holder_moved_on"),
            "{counts:?}"
        );
        assert!(
            !broker
                .store()
                .session(session.id)
                .unwrap()
                .status
                .is_closed()
        );
    }

    /// Journal a coordinated write left `running` by `pid`, last written at
    /// `updated_at`.
    #[cfg(unix)]
    fn running_write(broker: &mut Broker, session_id: i64, pid: i64, updated_at: i64) -> i64 {
        broker
            .store()
            .connection()
            .execute(
                "INSERT INTO coordinated_operations (session_id, provider, repository, \
                 scope, effect, status, command_json, pid, created_at, updated_at) \
                 VALUES (?1, 'git', 'fixture', 'scope', 'write', 'running', '[]', ?2, 1, ?3)",
                rusqlite::params![session_id, pid, updated_at],
            )
            .unwrap();
        broker.store().connection().last_insert_rowid()
    }

    /// The pid of a process that has exited.
    #[cfg(unix)]
    fn exited_pid() -> i64 {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = i64::from(child.id());
        child.wait().unwrap();
        pid
    }

    /// A guarded command's receipt in `phase`, last written `age_ms` ago.
    #[cfg(unix)]
    fn receipt_in(broker: &mut Broker, session_id: i64, phase: &str, age_ms: i64) {
        let receipt = broker
            .store()
            .begin_guarded_exec_receipt(session_id)
            .unwrap();
        broker
            .store()
            .connection()
            .execute(
                "UPDATE guarded_exec_receipts SET phase = ?1, updated_at_ms = ?2, \
                 created_at_ms = min(created_at_ms, ?2) \
                 WHERE receipt_id = ?3",
                rusqlite::params![phase, crate::clock::epoch_ms() - age_ms, receipt],
            )
            .unwrap();
    }

    /// A receipt left `running` and quiet past the stale grace by a command
    /// that died no longer keeps its session (the keep decision only: the
    /// row is untouched). A recent receipt, an `outcome_unknown` one and a
    /// session whose recorded pid is alive still keep it.
    #[cfg(unix)]
    #[test]
    fn a_quiet_receipt_of_a_dead_command_stops_keeping_the_session() {
        let (_repository, _storage, mut broker) = fixture();
        let recorder = crate::phase_telemetry::Recorder::default();
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let day = 48 * 3_600_000;
        let quiet = broker.start_worktree("quiet receipt", None).unwrap();
        receipt_in(&mut broker, quiet.id, "running", day);
        let starting = broker
            .start_worktree("quiet starting receipt", None)
            .unwrap();
        receipt_in(&mut broker, starting.id, "starting", day);
        let recent = broker.start_worktree("recent receipt", None).unwrap();
        receipt_in(&mut broker, recent.id, "running", 23 * 3_600_000);
        let unknown = broker.start_worktree("unknown receipt", None).unwrap();
        receipt_in(&mut broker, unknown.id, "outcome_unknown", day);
        let alive = broker.start_worktree("live session pid", None).unwrap();
        receipt_in(&mut broker, alive.id, "running", day);
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET pid = ?1 WHERE id = ?2",
                rusqlite::params![i64::from(std::process::id()), alive.id],
            )
            .unwrap();
        for session in [&quiet, &starting, &recent, &unknown, &alive] {
            assert!(
                broker
                    .session_operations_unresolved_since_boot(session.id)
                    .unwrap(),
                "{}",
                session.id
            );
        }
        assert!(
            !broker
                .session_operations_unresolved_ignoring_dead_receipts(quiet.id)
                .unwrap()
        );
        assert!(
            !broker
                .session_operations_unresolved_ignoring_dead_receipts(starting.id)
                .unwrap()
        );
        for session in [&recent, &unknown, &alive] {
            assert!(
                broker
                    .session_operations_unresolved_ignoring_dead_receipts(session.id)
                    .unwrap(),
                "{}",
                session.id
            );
        }
        assert_eq!(
            recorder
                .totals()
                .1
                .get("receipt_stale_keep_skipped")
                .copied(),
            Some(2)
        );
        let phase: String = broker
            .store()
            .connection()
            .query_row(
                "SELECT phase FROM guarded_exec_receipts WHERE session_id = ?1",
                [quiet.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(phase, "running");
        // The close lanes judge it the same way.
        assert!(
            broker
                .running_work_keep(quiet.id, None, false, false)
                .is_none()
        );
        assert!(
            broker
                .running_work_keep(recent.id, None, false, false)
                .is_some()
        );
    }

    /// A coordinated write still `running` whose owner process is proven
    /// gone, past the stale grace, no longer keeps its session. The row is
    /// never rewritten, and closing the session records the fact once.
    #[cfg(unix)]
    #[test]
    fn a_running_operation_whose_owner_is_gone_stops_keeping_the_session() {
        let (_repository, _storage, mut broker) = fixture();
        let recorder = crate::phase_telemetry::Recorder::default();
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let session = broker.start_worktree("operation owner gone", None).unwrap();
        let operation = running_write(&mut broker, session.id, exited_pid(), 1);
        assert!(
            !broker
                .session_operations_unresolved_since_boot(session.id)
                .unwrap()
        );
        assert_eq!(
            recorder
                .totals()
                .1
                .get("operation_orphaned_keep_skipped")
                .copied(),
            Some(1)
        );

        // Only the keep changes: the row stays running, and recording the
        // fact is idempotent.
        broker.record_orphaned_operations_after_close(session.id);
        broker.record_orphaned_operations_after_close(session.id);
        let (status, finished): (String, Option<i64>) = broker
            .store()
            .connection()
            .query_row(
                "SELECT status, finished_at FROM coordinated_operations WHERE id = ?1",
                [operation],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((status.as_str(), finished), ("running", None));
        let events: i64 = broker
            .store()
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM events WHERE kind = ?1 AND session_id = ?2",
                rusqlite::params![crate::events::OPERATION_ORPHANED_RUNNING, session.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(events, 1);
    }

    /// A running write whose owner lives, one too recent to judge, and one
    /// whose recorded provider process cannot be proven gone all still keep
    /// their session, and none is recorded as orphaned.
    #[cfg(unix)]
    #[test]
    fn a_running_operation_without_proof_of_a_gone_owner_still_keeps_the_session() {
        let (_repository, _storage, mut broker) = fixture();
        let recorder = crate::phase_telemetry::Recorder::default();
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let gone_pid = exited_pid();

        let alive = broker
            .start_worktree("operation owner alive", None)
            .unwrap();
        running_write(&mut broker, alive.id, i64::from(std::process::id()), 1);
        let recent = broker
            .start_worktree("operation owner gone, just now", None)
            .unwrap();
        running_write(
            &mut broker,
            recent.id,
            gone_pid,
            crate::clock::epoch_ms() - 60_000,
        );
        // The owner is gone but the provider it recorded is not.
        let provider = broker
            .start_worktree("operation provider alive", None)
            .unwrap();
        let provider_operation = running_write(&mut broker, provider.id, gone_pid, 1);
        // SAFETY: getpgrp only reads this process's group.
        let own_group = unsafe { libc::getpgrp() };
        let live_provider = crate::file_lock::artifact_use::ProcessStartIdentity::capture(
            std::process::id() as i32,
            own_group,
        )
        .unwrap();
        broker
            .store()
            .connection()
            .execute(
                "UPDATE coordinated_operations SET details_json = ?1 WHERE id = ?2",
                rusqlite::params![
                    serde_json::json!({ "provider_process": live_provider }).to_string(),
                    provider_operation
                ],
            )
            .unwrap();
        for session in [&alive, &recent, &provider] {
            assert!(
                broker
                    .session_operations_unresolved_since_boot(session.id)
                    .unwrap(),
                "{}",
                session.id
            );
            broker.record_orphaned_operations_after_close(session.id);
        }
        assert!(
            !recorder
                .totals()
                .1
                .contains_key("operation_orphaned_keep_skipped")
        );
        let events: i64 = broker
            .store()
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM events WHERE kind = ?1",
                [crate::events::OPERATION_ORPHANED_RUNNING],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(events, 0);
    }

    /// A session with neither a held claim nor running work passes the
    /// pre-check and is judged in full, exactly as before: it runs Git and
    /// the landing proof, and closes.
    #[cfg(unix)]
    #[test]
    fn a_session_the_landed_precheck_passes_is_judged_in_full() {
        let (repository, _storage, mut broker) = fixture();
        let (session, mut table) = precheck_session(
            &mut broker,
            repository.path(),
            "landed and idle",
            false,
            true,
        );
        let (outcome, counts) = precheck_judgement(&mut broker, &session, &mut table);
        assert_eq!(outcome, AbandonedSessionCloseOutcome::Closed, "{counts:?}");
        for declined in [
            "landed_precheck_declined_lease_held",
            "landed_precheck_declined_operation_active",
            "landed_precheck_declined_operation_unknown",
        ] {
            assert!(!counts.contains_key(declined), "{declined}: {counts:?}");
        }
        assert!(counts.contains_key("subprocess_git"), "{counts:?}");
        assert!(counts.contains_key("landed_proof"), "{counts:?}");
    }

    struct ReleaseHookOnDrop(PathBuf);

    impl Drop for ReleaseHookOnDrop {
        fn drop(&mut self) {
            let _ = std::fs::write(&self.0, b"continue");
        }
    }

    #[test]
    fn local_commit_hook_does_not_hold_the_repository_lock_needed_by_fetch() {
        use crate::operations::{CoordinatedCommand, QueueWait};
        use crate::types::{OperationEffect, OperationProvider};

        let (repository, storage, mut commit_broker) = fixture();
        git(repository.path(), &["config", "user.name", "Fixture"]);
        git(
            repository.path(),
            &["config", "user.email", "fixture@example.invalid"],
        );
        let session = commit_broker
            .start_worktree("session-local commit with a waiting hook", None)
            .unwrap();
        let worktree = PathBuf::from(&session.worktree_path)
            .canonicalize()
            .unwrap();
        commit_broker
            .claim_lease(session.id, "tracked.txt", None)
            .unwrap();
        std::fs::write(worktree.join("tracked.txt"), "committed by the session\n").unwrap();
        git(&worktree, &["add", "tracked.txt"]);

        let bare = tempfile::tempdir().unwrap();
        git(bare.path(), &["init", "--bare", "-q"]);
        let bare_path = bare.path().to_string_lossy().into_owned();
        git(repository.path(), &["push", &bare_path, "main"]);

        let ssh_proxy = tempfile::tempdir().unwrap();
        let ssh_proxy_path = ssh_proxy.path().join("ssh-proxy");
        let quoted_bare_path = crate::broker::shell_quote(&bare_path);
        std::fs::write(
            &ssh_proxy_path,
            format!("#!/bin/sh\nexec git upload-pack {quoted_bare_path}\n"),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mut permissions = std::fs::metadata(&ssh_proxy_path).unwrap().permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(&ssh_proxy_path, permissions).unwrap();
        }
        let ssh_proxy_command = crate::broker::shell_quote(&ssh_proxy_path.to_string_lossy());
        git(
            repository.path(),
            &["config", "core.sshCommand", &ssh_proxy_command],
        );
        git(repository.path(), &["config", "ssh.variant", "ssh"]);
        git(
            repository.path(),
            &["remote", "add", "origin", "git@github.com:example/repo.git"],
        );

        let hooks = tempfile::tempdir().unwrap();
        let entered = hooks.path().join("pre-commit-entered");
        let release = hooks.path().join("release-pre-commit");
        let script = format!(
            "#!/bin/sh\nprintf entered > '{}'\nwhile [ ! -f '{}' ]; do sleep 0.02; done\n",
            entered.display(),
            release.display()
        );
        let hook = hooks.path().join("pre-commit");
        std::fs::write(&hook, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mut permissions = std::fs::metadata(&hook).unwrap().permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(&hook, permissions).unwrap();
        }
        let hooks_path = hooks.path().to_string_lossy().into_owned();
        git(&worktree, &["config", "core.hooksPath", &hooks_path]);

        let session_id = session.id;
        let commit_worktree = worktree.clone();
        let commit = std::thread::spawn(move || {
            commit_broker.guarded_commit_for_cli(
                session_id,
                &commit_worktree,
                &["-m".into(), "session commit".into()],
                true,
                false,
                None,
            )
        });
        let _release_hook = ReleaseHookOnDrop(release.clone());
        let hook_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !entered.exists() && std::time::Instant::now() < hook_deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if !entered.exists() {
            let _ = std::fs::write(&release, b"continue");
            let result = commit.join().unwrap();
            panic!("pre-commit hook never entered; commit result: {result:?}");
        }

        let mut fetch_broker = storage.open(repository.path()).unwrap();
        let cleanup = fetch_broker.cleanup(session_id, true);
        assert!(
            matches!(
                &cleanup,
                Err(BrokerOpError::CleanupSessionNotTerminal { .. })
            ),
            "cleanup must leave a session worktree alone while its commit hook is running: {cleanup:?}"
        );
        assert!(worktree.is_dir(), "the active commit worktree was removed");
        let unrelated_session = fetch_broker
            .start_worktree("unrelated session while another commit hook waits", None)
            .unwrap();
        let fetch = fetch_broker.run_coordinated_operation_with_wait(
            CoordinatedCommand {
                session_id,
                provider: OperationProvider::Git,
                repository: Some("example/repo".into()),
                resolved_target: None,
                scope: None,
                declared_effect: Some(OperationEffect::Write),
                destructive_confirmed: false,
                cross_session: None,
                ref_write_acknowledged: false,
                authorization_reason: Some(
                    "verify a coordinated fetch can proceed during a session-local commit hook"
                        .into(),
                ),
                args: vec!["fetch".into(), "origin".into()],
            },
            QueueWait::Seconds(4),
        );
        std::fs::write(&release, b"continue").unwrap();
        let committed = commit.join().unwrap().unwrap();
        let fetched = fetch.expect("coordinated fetch should finish while the hook is waiting");
        assert!(fetched.ok(), "{fetched:?}");
        assert!(committed.ok, "{committed:?}");
        assert!(committed.post_commit_audit_complete, "{committed:?}");
        assert_eq!(
            committed.committed_paths.as_deref().unwrap(),
            &["tracked.txt".to_owned()]
        );
        fetch_broker.close(unrelated_session.id).unwrap();
        fetch_broker.cleanup(unrelated_session.id, true).unwrap();
    }

    /// The stamp the abandoned-session close compares under the lifecycle
    /// claim moves with a commit and with a staged change, and stays put
    /// when nothing happened.
    #[test]
    fn the_abandonment_stamp_moves_with_a_commit_or_a_staged_change() {
        let (_repository, _storage, mut broker) = fixture();
        let session = broker.start_worktree("abandonment stamp", None).unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        git(&worktree, &["config", "user.name", "Fixture"]);
        git(
            &worktree,
            &["config", "user.email", "fixture@example.invalid"],
        );
        let stamp = || super::abandonment_checkout_stamp(&session);
        let first = stamp();
        assert!(
            first.head.is_some() && first.branch_tip.is_some(),
            "{first:?}"
        );
        assert_eq!(stamp(), first, "nothing happened");

        std::fs::write(worktree.join("staged.txt"), "staged\n").unwrap();
        git(&worktree, &["add", "staged.txt"]);
        let staged = stamp();
        assert_ne!(staged.index, first.index, "a staged change moves the index");
        assert_eq!(staged.head, first.head);

        git(&worktree, &["commit", "-qm", "late commit"]);
        let committed = stamp();
        assert_ne!(committed.head, first.head, "a commit moves HEAD");
        assert_ne!(committed.branch_tip, first.branch_tip, "and the branch tip");
    }

    #[test]
    fn local_commit_refuses_a_staged_path_without_session_ownership_before_dispatch() {
        let (_repository, _storage, mut broker) = fixture();
        let session = broker
            .start_worktree("session-local commit preflight", None)
            .unwrap();
        let worktree = PathBuf::from(&session.worktree_path)
            .canonicalize()
            .unwrap();
        std::fs::write(worktree.join("tracked.txt"), "unleased staged change\n").unwrap();
        git(&worktree, &["add", "tracked.txt"]);
        let head_before = GitRepo::discover(&worktree).unwrap().head_commit().unwrap();

        let error = broker
            .guarded_commit_for_cli(
                session.id,
                &worktree,
                &["-m".into(), "must not run".into()],
                true,
                false,
                None,
            )
            .unwrap_err();

        assert!(
            matches!(error, BrokerOpError::OwnershipViolation { .. }),
            "{error}"
        );
        assert_eq!(
            GitRepo::discover(&worktree).unwrap().head_commit().unwrap(),
            head_before
        );
        assert!(
            broker
                .store
                .guarded_exec_receipts(session.id, 10)
                .unwrap()
                .is_empty(),
            "a preflight refusal must happen before a guarded-exec receipt is created"
        );
        assert!(
            GitRepo::discover(&worktree)
                .unwrap()
                .dirty_and_untracked_paths()
                .unwrap()
                .0
                .contains(&"tracked.txt".to_owned()),
            "the staged edit must remain available for the user"
        );
    }

    /// A commit Git itself refuses (here: nothing staged) is the command's
    /// own failure; one that also fails a broker check is not.
    #[test]
    fn a_commit_git_refuses_is_the_commands_own_failure() {
        let (_repository, _storage, mut broker) = fixture();
        let session = broker
            .start_worktree("session-local commit with nothing staged", None)
            .unwrap();
        let worktree = PathBuf::from(&session.worktree_path)
            .canonicalize()
            .unwrap();
        let mut report = broker
            .guarded_commit_for_cli(
                session.id,
                &worktree,
                &["-m".into(), "nothing staged".into()],
                true,
                false,
                None,
            )
            .unwrap();
        assert!(!report.ok);
        assert!(!report.execution.command_success);
        assert!(report.commit_command_failed_alone(), "{report:?}");
        report.execution.ownership_ok = false;
        assert!(!report.commit_command_failed_alone());
        report.execution.ownership_ok = true;
        report.post_commit_audit_complete = false;
        assert!(!report.commit_command_failed_alone());
    }

    #[test]
    fn local_commit_refuses_foreign_cwd_and_closed_session_before_dispatch() {
        let (repository, _storage, mut broker) = fixture();
        let session = broker
            .start_worktree("session-local commit scope refusal", None)
            .unwrap();
        let worktree = PathBuf::from(&session.worktree_path)
            .canonicalize()
            .unwrap();
        let head_before = GitRepo::discover(&worktree).unwrap().head_commit().unwrap();

        let foreign_cwd = broker
            .guarded_commit_for_cli(
                session.id,
                repository.path(),
                &["-m".into(), "must not run".into()],
                true,
                false,
                None,
            )
            .unwrap_err();
        assert!(
            matches!(foreign_cwd, BrokerOpError::SessionCommitRefused { .. }),
            "{foreign_cwd}"
        );

        broker
            .store
            .set_session_status(session.id, crate::SessionStatus::Closed, None)
            .unwrap();
        let closed = broker
            .guarded_commit_for_cli(
                session.id,
                &worktree,
                &["-m".into(), "must not run".into()],
                true,
                false,
                None,
            )
            .unwrap_err();
        assert!(
            matches!(closed, BrokerOpError::SessionCommitRefused { .. }),
            "{closed}"
        );
        assert_eq!(
            GitRepo::discover(&worktree).unwrap().head_commit().unwrap(),
            head_before
        );
        assert!(
            broker
                .store
                .guarded_exec_receipts(session.id, 10)
                .unwrap()
                .is_empty(),
            "scope refusals must happen before a guarded-exec receipt is created"
        );
    }

    #[test]
    fn local_commit_refuses_inherited_git_routing_environment_before_dispatch() {
        const CHILD_MODE: &str = "AETHYME_SESSION_COMMIT_ENV_TEST_CHILD";
        const TEST: &str = "broker::leases::generic_guarded_exec_tests::local_commit_refuses_inherited_git_routing_environment_before_dispatch";
        if std::env::var_os(CHILD_MODE).is_some() {
            let (_repository, _storage, mut broker) = fixture();
            let session = broker
                .start_worktree("session-local commit environment refusal", None)
                .unwrap();
            let worktree = PathBuf::from(&session.worktree_path)
                .canonicalize()
                .unwrap();
            let head_before = GitRepo::discover(&worktree).unwrap().head_commit().unwrap();

            // SAFETY: this test re-executes only itself in a child process;
            // no other test or concurrent environment reader runs there.
            unsafe { std::env::set_var("GIT_DIR", "/untrusted/git-dir") };
            let refusal = broker
                .guarded_commit_for_cli(
                    session.id,
                    &worktree,
                    &["-m".into(), "must not run".into()],
                    true,
                    false,
                    None,
                )
                .unwrap_err();
            // SAFETY: the same isolated test process is still the only code
            // running here, and restoring precedes any later Git use.
            unsafe { std::env::remove_var("GIT_DIR") };
            assert!(
                matches!(refusal, BrokerOpError::SessionCommitRefused { .. }),
                "{refusal}"
            );
            assert_eq!(
                GitRepo::discover(&worktree).unwrap().head_commit().unwrap(),
                head_before
            );
            assert!(
                broker
                    .store
                    .guarded_exec_receipts(session.id, 10)
                    .unwrap()
                    .is_empty(),
                "environment refusal must happen before a receipt is created"
            );
            println!("AETHYME_SESSION_COMMIT_ENV_ASSERTIONS_OK");
            return;
        }

        let mut child = Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", TEST, "--nocapture"]);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                child.env_remove(key);
            }
        }
        let output = child.env(CHILD_MODE, "1").output().unwrap();
        assert!(
            output.status.success(),
            "child test failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout)
                .contains("AETHYME_SESSION_COMMIT_ENV_ASSERTIONS_OK"),
            "the child must execute the assertions, not only exit successfully:\n{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }

    #[test]
    fn local_commit_audits_a_foreign_path_added_by_a_hook_after_dispatch() {
        let (repository, _storage, mut broker) = fixture();
        git(repository.path(), &["config", "user.name", "Fixture"]);
        git(
            repository.path(),
            &["config", "user.email", "fixture@example.invalid"],
        );
        let session = broker
            .start_worktree("session-local commit hook ownership audit", None)
            .unwrap();
        let worktree = PathBuf::from(&session.worktree_path)
            .canonicalize()
            .unwrap();
        broker.claim_lease(session.id, "tracked.txt", None).unwrap();
        std::fs::write(worktree.join("tracked.txt"), "leased edit\n").unwrap();
        git(&worktree, &["add", "tracked.txt"]);

        let hooks = tempfile::tempdir().unwrap();
        let hook = hooks.path().join("pre-commit");
        std::fs::write(
            &hook,
            "#!/bin/sh\nprintf 'hook edit\\n' > hook-added.txt\ngit add -- hook-added.txt\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mut permissions = std::fs::metadata(&hook).unwrap().permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(&hook, permissions).unwrap();
        }
        let hooks_path = hooks.path().to_string_lossy().into_owned();
        git(&worktree, &["config", "core.hooksPath", &hooks_path]);

        let head_before = GitRepo::discover(&worktree).unwrap().head_commit().unwrap();
        let report = broker
            .guarded_commit_for_cli(
                session.id,
                &worktree,
                &["-m".into(), "hook adds an unowned path".into()],
                true,
                false,
                None,
            )
            .unwrap();

        assert!(report.execution.command_success, "{report:?}");
        assert!(
            !report.ok,
            "the commit must not pass ownership audit: {report:?}"
        );
        assert!(report.post_commit_audit_complete, "{report:?}");
        assert_ne!(report.head_after.as_deref(), Some(head_before.as_str()));
        let paths = report
            .committed_paths
            .as_ref()
            .expect("complete path census");
        assert!(paths.iter().any(|path| path == "tracked.txt"), "{paths:?}");
        assert!(
            paths.iter().any(|path| path == "hook-added.txt"),
            "{paths:?}"
        );
        assert!(!report.committed_ownership.as_ref().unwrap().ok);
        assert!(worktree.join("hook-added.txt").is_file());
        assert!(
            !report.execution_receipt_id.is_empty(),
            "the command's durable receipt remains available for investigation"
        );
    }

    /// `broker commit` names no phases itself, so before these spans its
    /// metric line attributed under a tenth of its time: the Git command and
    /// its hooks ran inside guarded exec, whose timings only `broker exec`
    /// copied into its line.
    #[test]
    fn local_commit_records_where_its_time_goes() {
        let (repository, _storage, mut broker) = fixture();
        git(repository.path(), &["config", "user.name", "Fixture"]);
        git(
            repository.path(),
            &["config", "user.email", "fixture@example.invalid"],
        );
        let session = broker
            .start_worktree("session-local commit telemetry", None)
            .unwrap();
        let worktree = PathBuf::from(&session.worktree_path)
            .canonicalize()
            .unwrap();
        broker.claim_lease(session.id, "tracked.txt", None).unwrap();
        std::fs::write(worktree.join("tracked.txt"), "leased edit\n").unwrap();
        git(&worktree, &["add", "tracked.txt"]);

        let recorder = crate::phase_telemetry::Recorder::default();
        let report = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker
                .guarded_commit_for_cli(
                    session.id,
                    &worktree,
                    &["-m".into(), "record the phases".into()],
                    true,
                    false,
                    None,
                )
                .unwrap()
        };

        assert!(report.execution.command_success, "{report:?}");
        let (_, counts) = recorder.totals();
        for phase in [
            "commit_preflight",
            "precheck",
            "exec_precheck_session",
            "exec_precheck_census",
            "exec_precheck_receipt",
            "exec_precheck_artifact_use",
            "command_and_supervision",
            "postcheck",
            "exec_postcheck_receipt",
            "exec_postcheck_census",
            "exec_postcheck_audit",
            "exec_postcheck_overlap_changes",
            "commit_post_audit",
        ] {
            assert_eq!(counts.get(phase), Some(&1), "{phase}: {counts:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn guarded_exec_and_claim_do_not_probe_unrelated_live_worktrees() {
        const CHILD_MODE: &str = "AETHYME_GUARDED_EXEC_TRACE_CHILD";
        const TEST: &str = "broker::leases::generic_guarded_exec_tests::guarded_exec_and_claim_do_not_probe_unrelated_live_worktrees";
        if std::env::var_os(CHILD_MODE).is_some() {
            let (_repository, _storage, mut broker) = fixture();
            let actor = broker
                .start_worktree("guarded exec trace actor", None)
                .unwrap();
            let peer = broker
                .start_worktree("guarded exec trace peer", None)
                .unwrap();
            let actor_root = PathBuf::from(&actor.worktree_path).canonicalize().unwrap();
            let peer_root = PathBuf::from(&peer.worktree_path).canonicalize().unwrap();
            std::fs::write(peer_root.join("tracked.txt"), "peer edit\n").unwrap();
            broker.claim_lease(actor.id, "tracked.txt", None).unwrap();
            assert!(
                broker
                    .coordinating_session_ids()
                    .unwrap()
                    .contains(&peer.id),
                "the peer must be a live coordinator so the old global refresh would scan it"
            );
            broker
                .store
                .meta_set("leases.refreshed_at_ms", "12345")
                .unwrap();
            let trace = PathBuf::from(
                std::env::var_os("GIT_TRACE2_EVENT").expect("parent supplies a private trace path"),
            );
            std::fs::write(&trace, b"").unwrap();

            let claim = broker.claim_lease(actor.id, "tracked.txt", None).unwrap();
            assert!(claim.accepted);
            assert_eq!(
                broker
                    .store
                    .meta_get("leases.refreshed_at_ms")
                    .unwrap()
                    .as_deref(),
                Some("12345"),
                "an explicit claim must not refresh the global diagnostic snapshot"
            );

            let report = broker
                .guarded_exec_with_env_heartbeat_and_mode(
                    actor.id,
                    &[
                        "/bin/sh".into(),
                        "-c".into(),
                        "printf guarded > tracked.txt".into(),
                    ],
                    &[],
                    || Ok(()),
                    || crate::inline_exec_supervisor::GenericExecMode::Supervised,
                )
                .unwrap();
            assert!(report.command_success);
            assert!(report.ownership_ok);
            assert_eq!(
                broker
                    .store
                    .meta_get("leases.refreshed_at_ms")
                    .unwrap()
                    .as_deref(),
                Some("12345"),
                "guarded exec must not claim the global diagnostic snapshot was refreshed"
            );

            let worktrees: Vec<PathBuf> = std::fs::read_to_string(&trace)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
                .filter(|event| event["event"] == "def_repo")
                .filter_map(|event| event["worktree"].as_str().map(PathBuf::from))
                .map(|path| path.canonicalize().unwrap_or(path))
                .collect();
            assert!(
                worktrees.iter().any(|path| path == &actor_root),
                "the trace must observe Git in the guarded checkout: {worktrees:?}"
            );
            assert!(
                !worktrees.iter().any(|path| path == &peer_root),
                "claim and guarded exec must not start Git in an unrelated live checkout: {worktrees:?}"
            );
            println!("AETHYME_GUARDED_EXEC_TRACE_ASSERTIONS_OK");
            return;
        }

        let parent = tempfile::tempdir().unwrap();
        let parent_path = parent.path().canonicalize().unwrap();
        let trace = parent_path.join("git-trace.jsonl");
        let home = parent_path.join("home");
        std::fs::create_dir(&home).unwrap();
        let global_config = parent_path.join("empty-git-config");
        std::fs::write(
            &global_config,
            b"[maintenance]\n\tauto = false\n[gc]\n\tauto = 0\n",
        )
        .unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", TEST, "--nocapture"]);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                child.env_remove(key);
            }
        }
        let output = child
            .env(CHILD_MODE, "1")
            .env("HOME", &home)
            .env("GIT_CONFIG_GLOBAL", &global_config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TRACE2_EVENT", &trace)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "child test failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout)
                .contains("AETHYME_GUARDED_EXEC_TRACE_ASSERTIONS_OK"),
            "the child must execute the assertions, not only exit successfully:\n{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }

    #[test]
    fn guarded_exec_preserves_out_of_lease_and_foreign_checks_and_reports_holder() {
        let (_repository, _storage, mut broker) = fixture();
        let actor = broker
            .start_worktree("guarded ownership actor", None)
            .unwrap();
        let holder = broker
            .start_worktree("guarded ownership holder", None)
            .unwrap();
        broker
            .store
            .connection()
            .execute(
                "UPDATE sessions SET pid = NULL, status = 'active', last_activity_at = ?1 WHERE id = ?2",
                rusqlite::params![crate::clock::epoch_ms(), holder.id],
            )
            .unwrap();
        broker.claim_lease(holder.id, "tracked.txt", None).unwrap();
        let holder_view = broker
            .agents_snapshot(crate::clock::epoch_ms())
            .unwrap()
            .into_iter()
            .find(|agent| agent.session.id == holder.id)
            .unwrap();
        assert_eq!(
            holder_view.pid_alive, None,
            "the holder has unknown process evidence"
        );
        assert_eq!(holder_view.derived_status, crate::SessionStatus::Active);

        let guarded_write = |broker: &mut Broker, target: &str, value: &str| {
            broker
                .guarded_exec_with_env_heartbeat_and_mode(
                    actor.id,
                    &[
                        "/bin/sh".into(),
                        "-c".into(),
                        "printf '%s' \"$VALUE\" > \"$TARGET\"".into(),
                    ],
                    &[
                        ("TARGET".into(), target.into()),
                        ("VALUE".into(), value.into()),
                    ],
                    || Ok(()),
                    || crate::inline_exec_supervisor::GenericExecMode::Supervised,
                )
                .unwrap()
        };

        let outside = guarded_write(&mut broker, "tracked.txt", "unclaimed change\n");
        assert_eq!(
            outside
                .phase_timings_ms
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            vec!["command_and_supervision", "postcheck", "precheck"]
        );
        assert!(!outside.ownership_ok);
        assert!(
            outside
                .outside_lease_paths
                .iter()
                .any(|path| path == "tracked.txt")
        );
        assert!(
            outside.conflicting_leases.is_empty(),
            "another session's lease never refuses a guarded exec"
        );
        assert!(
            outside
                .warned_leases
                .iter()
                .any(|lease| lease.session_id == holder.id && lease.path == "tracked.txt"),
            "the holder has unknown PID evidence but remains active, so its lease is reported"
        );

        let actor_root = PathBuf::from(&actor.worktree_path);
        std::fs::write(actor_root.join("foreign.txt"), "before\n").unwrap();
        broker
            .store
            .set_session_foreign_files(actor.id, &["foreign.txt".to_owned()])
            .unwrap();
        let foreign = guarded_write(&mut broker, "foreign.txt", "changed foreign content\n");
        assert!(!foreign.ownership_ok);
        assert!(
            foreign
                .foreign_paths
                .iter()
                .any(|path| path == "foreign.txt")
        );
        assert!(
            foreign
                .outside_lease_paths
                .iter()
                .any(|path| path == "foreign.txt")
        );

        broker.claim_lease(actor.id, "foreign.txt", None).unwrap();
        let explicitly_owned = guarded_write(&mut broker, "foreign.txt", "claimed change\n");
        assert!(explicitly_owned.ownership_ok);
        assert!(
            explicitly_owned
                .outside_lease_paths
                .iter()
                .all(|path| path != "foreign.txt")
        );
        assert!(
            explicitly_owned
                .foreign_paths
                .iter()
                .all(|path| path != "foreign.txt")
        );
    }

    #[test]
    fn lease_claim_preparation_budget_is_positive_and_capped() {
        assert_eq!(
            lease_claim_preparation_budget_ms_from(None),
            DEFAULT_LEASE_CLAIM_PREPARATION_BUDGET_MS
        );
        assert_eq!(
            lease_claim_preparation_budget_ms_from(Some(" 1250 ")),
            1_250
        );
        assert_eq!(
            lease_claim_preparation_budget_ms_from(Some("90000")),
            DEFAULT_LEASE_CLAIM_PREPARATION_BUDGET_MS
        );
        assert_eq!(
            lease_claim_preparation_budget_ms_from(Some("0")),
            DEFAULT_LEASE_CLAIM_PREPARATION_BUDGET_MS
        );
        assert_eq!(
            lease_claim_preparation_budget_ms_from(Some("invalid")),
            DEFAULT_LEASE_CLAIM_PREPARATION_BUDGET_MS
        );
    }

    #[test]
    fn stale_and_live_path_leases_are_informational() {
        let (repository, _storage, mut broker) = fixture();
        let holder = broker.start_worktree("lease holder", None).unwrap();
        let claimant = broker.start_worktree("lease claimant", None).unwrap();
        broker.claim_lease(holder.id, "shared.txt", None).unwrap();

        let live_claim = broker
            .claim_lease(claimant.id, "shared.txt", None)
            .expect("an active explicit lease informs and never refuses a claim");
        assert!(live_claim.accepted);
        assert!(live_claim.blockers.is_empty());
        assert!(
            live_claim
                .warnings
                .iter()
                .any(|warning| warning.session_id == holder.id)
        );

        let missing_worktree = repository
            .path()
            .join("missing-stale-owner-worktree")
            .display()
            .to_string();
        broker
            .store
            .connection()
            .execute(
                "UPDATE sessions
                 SET status = 'stale', worktree_path = ?1, pid = NULL, last_activity_at = 0
                 WHERE id = ?2",
                rusqlite::params![missing_worktree, holder.id],
            )
            .unwrap();

        let report = broker.blockers();
        assert!(
            report
                .blockers
                .iter()
                .all(|blocker| blocker.kind != crate::BlockerKind::PathLease),
            "a stale path lease does not become a repository-wide blocker: {report:#?}"
        );

        let stale_claim = broker
            .claim_lease(claimant.id, "shared.txt", None)
            .expect("the shared policy treats a stale lease as informational");
        assert!(stale_claim.accepted);
        assert!(stale_claim.blockers.is_empty());
        assert!(
            stale_claim
                .warnings
                .iter()
                .any(|warning| warning.session_id == holder.id)
        );
    }

    #[test]
    fn timed_out_git_during_claim_preparation_records_no_explicit_claim() {
        use std::time::{Duration, Instant};

        let (_repository, _storage, mut broker) = fixture();
        let session = broker.start_worktree("bounded lease claim", None).unwrap();
        // Only an overlapping claim reads Git; one nothing overlaps has nothing
        // to time out.
        let holder = broker.start_worktree("overlapping holder", None).unwrap();
        broker
            .claim_lease(holder.id, "claim-target.txt", None)
            .unwrap();
        let explicit_before: i64 = broker
            .store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM leases
                 WHERE session_id = ?1 AND path = ?2 AND kind = 'explicit'",
                rusqlite::params![session.id, "claim-target.txt"],
                |row| row.get(0),
            )
            .unwrap();
        let claimed_events_before: i64 = broker
            .store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM events
                 WHERE session_id = ?1 AND kind = ?2",
                rusqlite::params![session.id, crate::events::LEASE_CLAIMED],
                |row| row.get(0),
            )
            .unwrap();
        let git_timeout_generation_before = crate::git::git_timeout_generation();

        let error = {
            // Simulate a Git command whose ordinary timeout is shorter than
            // the claim's overall budget. The ref helper returns `None`, but
            // the timeout generation must make the claim refuse instead of
            // treating it as a missing integration ref.
            let _expired_git_deadline =
                crate::git::limit_git_until(Instant::now() - Duration::from_millis(1));
            broker
                .claim_lease(session.id, "claim-target.txt", None)
                .unwrap_err()
        };

        assert!(
            matches!(error, BrokerOpError::LeaseClaimPreparationTimedOut { .. }),
            "unexpected error: {error}"
        );
        assert_ne!(
            crate::git::git_timeout_generation(),
            git_timeout_generation_before,
            "the test must exercise a timed-out Git read, not only an elapsed claim budget"
        );
        assert_eq!(
            crate::exit_status::for_broker_error(&error),
            crate::exit_status::ENVIRONMENT
        );
        let explicit_after: i64 = broker
            .store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM leases
                 WHERE session_id = ?1 AND path = ?2 AND kind = 'explicit'",
                rusqlite::params![session.id, "claim-target.txt"],
                |row| row.get(0),
            )
            .unwrap();
        let claimed_events_after: i64 = broker
            .store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM events
                 WHERE session_id = ?1 AND kind = ?2",
                rusqlite::params![session.id, crate::events::LEASE_CLAIMED],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(explicit_after, explicit_before);
        assert_eq!(claimed_events_after, claimed_events_before);
    }

    #[test]
    fn forced_supervised_generic_exec_preserves_environment_exit_and_ownership_audit() {
        let (_repository, _storage, mut broker) = fixture();
        let session = broker.start_worktree("generic guarded exec", None).unwrap();
        broker.claim_lease(session.id, "tracked.txt", None).unwrap();
        let mut heartbeats = 0;
        let report = broker
            .guarded_exec_with_env_heartbeat_and_mode(
                session.id,
                &[
                    "/bin/sh".into(),
                    "-c".into(),
                    "printf '%s:%s' \"$AETHYME_BROKER_SESSION_ID\" \"$CUSTOM_VALUE\" > tracked.txt; exit 7".into(),
                ],
                &[
                    ("AETHYME_BROKER_SESSION_ID".into(), "user-override".into()),
                    ("CUSTOM_VALUE".into(), "preserved".into()),
                ],
                || {
                    heartbeats += 1;
                    Ok(())
                },
                || crate::inline_exec_supervisor::GenericExecMode::Supervised,
            )
            .unwrap();

        assert!(heartbeats > 0);
        assert_eq!(report.exit_code, Some(7));
        assert!(!report.command_success);
        assert!(!report.ok);
        assert!(report.outside_lease_paths.is_empty());
        assert_eq!(report.touched_paths, vec!["tracked.txt".to_owned()]);
        assert_eq!(
            std::fs::read_to_string(Path::new(&session.worktree_path).join("tracked.txt")).unwrap(),
            "user-override:preserved"
        );
    }

    #[test]
    fn real_guarded_exec_holds_artifact_admission_until_child_settlement() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};

        let (_repository, _storage, mut broker) = fixture();
        let session = broker
            .start_worktree("artifact admission guarded exec", None)
            .unwrap();
        let main_root = broker.main_root().to_path_buf();
        let checkout = PathBuf::from(&session.worktree_path);
        let rendezvous = tempfile::tempdir().unwrap();
        let ready = rendezvous.path().join("ready");
        let release = rendezvous.path().join("release");
        let saw_ready = std::sync::Arc::new(AtomicBool::new(false));
        let was_busy = std::sync::Arc::new(AtomicBool::new(false));
        let heartbeat_ready = std::sync::Arc::clone(&saw_ready);
        let heartbeat_busy = std::sync::Arc::clone(&was_busy);
        let command = vec![
            "/bin/sh".into(),
            "-c".into(),
            "touch \"$READY_FILE\"; i=0; while [ ! -e \"$RELEASE_FILE\" ] && [ \"$i\" -lt 1000 ]; do i=$((i + 1)); /bin/sleep 0.01; done; [ -e \"$RELEASE_FILE\" ]".into(),
        ];
        let environment = vec![
            ("READY_FILE".into(), ready.to_string_lossy().into_owned()),
            (
                "RELEASE_FILE".into(),
                release.to_string_lossy().into_owned(),
            ),
        ];
        let report = broker
            .guarded_exec_with_env_heartbeat_and_mode(
                session.id,
                &command,
                &environment,
                move || {
                    let deadline = Instant::now() + Duration::from_secs(5);
                    while !ready.exists() && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    let ready_seen = ready.exists();
                    let busy = matches!(
                        crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                            &main_root, &checkout,
                        ),
                        Ok(
                            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                                crate::file_lock::artifact_use::ArtifactUseReclaimBlock::Contended
                            )
                        )
                    );
                    heartbeat_ready.store(ready_seen, Ordering::Release);
                    heartbeat_busy.store(busy, Ordering::Release);
                    std::fs::write(&release, b"continue").map_err(|source| {
                        BrokerOpError::Spawn {
                            command: "artifact admission test release signal".into(),
                            source,
                        }
                    })?;
                    Ok(())
                },
                || crate::inline_exec_supervisor::GenericExecMode::Supervised,
            )
            .unwrap();

        assert!(report.command_success);
        assert!(saw_ready.load(Ordering::Acquire));
        assert!(was_busy.load(Ordering::Acquire));
        assert!(matches!(
            crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                broker.main_root(),
                Path::new(&session.worktree_path),
            )
            .unwrap(),
            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(_)
        ));
    }

    #[test]
    fn supervised_exec_timeout_keeps_the_post_command_ownership_audit() {
        use std::time::Duration;

        let (_repository, _storage, mut broker) = fixture();
        let session = broker.start_worktree("timed guarded exec", None).unwrap();
        broker.claim_lease(session.id, "tracked.txt", None).unwrap();
        let report = broker
            .guarded_exec_for_cli(
                session.id,
                &[
                    "/bin/sh".into(),
                    "-c".into(),
                    "printf before-timeout > tracked.txt; sleep 30".into(),
                ],
                true,
                false,
                Some(Duration::from_millis(100)),
            )
            .unwrap()
            .report;

        assert!(report.command_timed_out);
        assert_eq!(report.exit_code, None);
        assert!(!report.command_success);
        assert!(report.ownership_ok);
        assert!(!report.ok);
        assert!(report.outside_lease_paths.is_empty());
        assert_eq!(report.touched_paths, vec!["tracked.txt".to_owned()]);
        assert_eq!(
            std::fs::read_to_string(Path::new(&session.worktree_path).join("tracked.txt")).unwrap(),
            "before-timeout"
        );
        assert!(matches!(
            crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                broker.main_root(),
                Path::new(&session.worktree_path),
            )
            .unwrap(),
            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(_)
        ));
    }

    #[test]
    fn timeout_before_start_confirmation_keeps_receipt_outcome_unknown() {
        let (_repository, _storage, mut broker) = fixture();
        let session = broker
            .start_worktree("unconfirmed timeout receipt", None)
            .unwrap();
        let (report, receipt_id, command_ran) = broker
            .guarded_exec_with_runner(
                session.id,
                &["/bin/sh".into(), "-c".into(), "exit 0".into()],
                true,
                |_session, _observation, _artifact_use, _dispatch| {
                    Ok(GuardedCommandResult {
                        exit_code: None,
                        succeeded: false,
                        timed_out: true,
                        command_started: false,
                        process_group_cleanup: "verified",
                    })
                },
            )
            .unwrap();

        assert!(report.command_timed_out);
        assert_eq!(command_ran, None);
        let receipt = broker
            .store
            .guarded_exec_receipt(session.id, receipt_id.as_deref().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(receipt.phase, "outcome_unknown");
        assert_eq!(receipt.command_outcome, "unknown");
        assert_eq!(receipt.process_group_cleanup, "verified");
        assert_eq!(receipt.process_revalidation, "not_revalidated");
    }

    #[test]
    fn not_started_dispatch_is_finalized_from_the_runner_result() {
        #[derive(Clone, Copy)]
        enum Failure {
            Setup,
            CleanupUnknown,
            CommandUnknown,
            CommandUnknownWithVerifiedCleanup,
        }

        let (_repository, _storage, mut broker) = fixture();
        let session = broker
            .start_worktree("deferred exec receipt", None)
            .unwrap();
        for failure in [
            Failure::Setup,
            Failure::CleanupUnknown,
            Failure::CommandUnknown,
            Failure::CommandUnknownWithVerifiedCleanup,
        ] {
            let result = broker.guarded_exec_with_runner(
                session.id,
                &["fake-command".into()],
                true,
                |_session, _observation, _artifact_use, dispatch| {
                    dispatch(GuardedExecDispatchEvent::NotStarted);
                    if matches!(failure, Failure::CommandUnknownWithVerifiedCleanup) {
                        dispatch(GuardedExecDispatchEvent::OutcomeUnknown("verified"));
                    }
                    Err(match failure {
                        Failure::Setup => BrokerOpError::Spawn {
                            command: "fake-command".into(),
                            source: std::io::Error::other("supervisor setup failed"),
                        },
                        Failure::CleanupUnknown => BrokerOpError::GuardedExecCleanupUnknown {
                            session_id: session.id,
                            reason: "helper cleanup could not be verified".into(),
                        },
                        Failure::CommandUnknown | Failure::CommandUnknownWithVerifiedCleanup => {
                            BrokerOpError::GuardedExecOutcomeUnknown {
                                session_id: session.id,
                                reason: "command result was not confirmed".into(),
                            }
                        }
                    })
                },
            );
            let error = match result {
                Err(error) => error,
                Ok(_) => panic!("simulated runner failure must be returned"),
            };

            let receipt = broker
                .store
                .guarded_exec_receipts(session.id, 100)
                .unwrap()
                .into_iter()
                .next()
                .expect("the pre-dispatch receipt should remain queryable");
            match failure {
                Failure::Setup => {
                    assert!(matches!(error, BrokerOpError::Spawn { .. }));
                    assert_eq!(receipt.phase, "not_started");
                    assert_eq!(receipt.command_outcome, "not_started");
                    assert_eq!(receipt.process_group_cleanup, "not_applicable");
                }
                Failure::CleanupUnknown => {
                    assert!(matches!(
                        error,
                        BrokerOpError::GuardedExecCleanupUnknown { .. }
                    ));
                    assert_eq!(receipt.phase, "outcome_unknown");
                    assert_eq!(receipt.command_outcome, "unknown");
                    assert_eq!(receipt.process_group_cleanup, "unknown");
                }
                Failure::CommandUnknown => {
                    assert!(matches!(
                        error,
                        BrokerOpError::GuardedExecOutcomeUnknown { .. }
                    ));
                    assert_eq!(receipt.phase, "outcome_unknown");
                    assert_eq!(receipt.command_outcome, "unknown");
                    assert_eq!(receipt.process_group_cleanup, "unknown");
                }
                Failure::CommandUnknownWithVerifiedCleanup => {
                    assert!(matches!(
                        error,
                        BrokerOpError::GuardedExecOutcomeUnknown { .. }
                    ));
                    assert_eq!(receipt.phase, "outcome_unknown");
                    assert_eq!(receipt.command_outcome, "unknown");
                    assert_eq!(receipt.process_group_cleanup, "verified");
                }
            }
        }
    }

    #[test]
    fn generic_heartbeat_abort_marks_outcome_unknown_and_stops_descendant() {
        use std::time::Duration;

        let (_repository, _storage, mut broker) = fixture();
        let session = broker
            .start_worktree("heartbeat guarded exec", None)
            .unwrap();
        let output = Path::new(&session.worktree_path).join("descendant.txt");
        let mut heartbeats = 0;
        let error = broker
            .guarded_exec_with_env_heartbeat_and_mode(
                session.id,
                &[
                    "/bin/sh".into(),
                    "-c".into(),
                    r#"(i=0; while [ "$i" -lt 500 ]; do printf x >> "$OUTPUT_PATH"; sleep 0.02; i=$((i + 1)); done) & wait"#.into(),
                ],
                &[("OUTPUT_PATH".into(), output.to_string_lossy().into_owned())],
                || {
                    heartbeats += 1;
                    if heartbeats >= 3 {
                        Err(crate::PreparationError::LivenessDeadlineElapsed.into())
                    } else {
                        Ok(())
                    }
                },
                || crate::inline_exec_supervisor::GenericExecMode::Supervised,
            )
            .unwrap_err();

        assert!(
            matches!(
                &error,
                BrokerOpError::GuardedExecOutcomeUnknown { session_id, reason }
                    if *session_id == session.id
                        && reason == "supervisor operation failed after command dispatch: preparation cache liveness deadline elapsed"
            ),
            "post-dispatch heartbeat failure lost its liveness cause: {error:?}"
        );
        let bytes_after_abort = std::fs::metadata(&output).unwrap().len();
        assert!(bytes_after_abort > 0, "descendant never started writing");
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(
            std::fs::metadata(output).unwrap().len(),
            bytes_after_abort,
            "a descendant continued writing after guarded exec returned"
        );
    }

    #[test]
    fn empty_generic_exec_refuses_before_selecting_a_helper() {
        let (_repository, _storage, mut broker) = fixture();
        let error = broker
            .guarded_exec_with_env_heartbeat_and_mode(
                0,
                &[],
                &[],
                || Ok(()),
                || panic!("helper mode was selected for empty argv"),
            )
            .unwrap_err();
        assert!(matches!(error, BrokerOpError::MissingExecCommand));
    }

    #[test]
    fn non_interactive_exec_refuses_wrong_helper_before_command_dispatch() {
        use std::os::unix::fs::PermissionsExt as _;

        let (_repository, _storage, mut broker) = fixture();
        let session = broker.start_worktree("wrong guarded helper", None).unwrap();
        let wrong_helper = tempfile::tempdir().unwrap();
        let executable = wrong_helper.path().join("not-aethyme-helper");
        std::fs::write(&executable, "#!/bin/sh\nexit 0\n").unwrap();
        let mut permissions = std::fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&executable, permissions).unwrap();
        broker = broker
            .with_agent_supervisor_executable(&executable)
            .unwrap();
        let marker = Path::new(&session.worktree_path).join("must-not-exist");

        let error = match broker.guarded_exec_for_cli(
            session.id,
            &[
                "/bin/sh".into(),
                "-c".into(),
                "printf launched > must-not-exist".into(),
            ],
            true,
            false,
            None,
        ) {
            Ok(_) => panic!("wrong helper must be refused"),
            Err(error) => error,
        };

        assert!(matches!(error, BrokerOpError::Spawn { .. }), "{error}");
        assert!(
            error.to_string().contains("helper did not become ready"),
            "wrong helper was not refused during readiness: {error}"
        );
        assert!(
            !marker.exists(),
            "guarded command ran without a ready helper"
        );
    }

    #[test]
    fn supervised_spawn_errors_preserve_direct_command_io_error_kind_and_os_code() {
        use std::os::unix::fs::PermissionsExt as _;

        let (_repository, _storage, mut broker) = fixture();
        let session = broker.start_worktree("spawn error fidelity", None).unwrap();
        let candidates = tempfile::tempdir().unwrap();
        let missing = candidates.path().join("missing-command");
        let non_executable = candidates.path().join("not-executable");
        std::fs::write(&non_executable, "#!/bin/sh\nexit 0\n").unwrap();
        let mut permissions = std::fs::metadata(&non_executable).unwrap().permissions();
        permissions.set_mode(0o644);
        std::fs::set_permissions(&non_executable, permissions).unwrap();

        let cases = [
            (
                "missing executable",
                vec![missing.to_string_lossy().into_owned()],
            ),
            (
                "non-executable file",
                vec![non_executable.to_string_lossy().into_owned()],
            ),
            (
                "NUL argument",
                vec![
                    "/bin/sh".into(),
                    "-c".into(),
                    "exit 0".into(),
                    "bad\0argument".into(),
                ],
            ),
        ];

        for (description, command) in cases {
            let direct = Command::new(&command[0])
                .args(&command[1..])
                .spawn()
                .expect_err("direct command unexpectedly started");
            let guarded = broker
                .guarded_exec_with_env_heartbeat_and_mode(
                    session.id,
                    &command,
                    &[],
                    || Ok(()),
                    || crate::inline_exec_supervisor::GenericExecMode::Supervised,
                )
                .expect_err("supervised command unexpectedly started");
            let BrokerOpError::Spawn { source, .. } = guarded else {
                panic!("{description} returned an unexpected error: {guarded}");
            };
            assert_eq!(source.kind(), direct.kind(), "{description}");
            assert_eq!(
                source.raw_os_error(),
                direct.raw_os_error(),
                "{description}"
            );
        }
    }

    #[test]
    fn v1_helper_refuses_v3_before_the_guarded_command_can_write() {
        use std::os::unix::fs::PermissionsExt as _;

        let (_repository, _storage, mut broker) = fixture();
        let session = broker
            .start_worktree("old helper readiness refusal", None)
            .unwrap();
        let old_helper = tempfile::tempdir().unwrap();
        let executable = old_helper.path().join("v1-helper");
        // A v1 helper's reserved-prefix dispatcher exits 125 for the v3 flag
        // before sending Ready or receiving a Run frame.
        let helper_arg = old_helper.path().join("received-flag");
        std::fs::write(
            &executable,
            format!(
                "#!/bin/sh\nprintf '%s' \"$1\" > '{}'\ncase \"$1\" in\n  --aethyme-inline-exec-supervisor-v1) exit 0 ;;\n  --aethyme-inline-exec-supervisor*) exit 125 ;;\n  *) exit 125 ;;\nesac\n",
                helper_arg.display()
            ),
        )
        .unwrap();
        let mut permissions = std::fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&executable, permissions).unwrap();
        let mut broker = broker
            .with_agent_supervisor_executable(&executable)
            .unwrap();
        let marker = Path::new(&session.worktree_path).join("v1-helper-must-not-run-command");

        let error = broker
            .guarded_exec_with_env_heartbeat_and_mode(
                session.id,
                &[
                    "/bin/sh".into(),
                    "-c".into(),
                    "printf launched > v1-helper-must-not-run-command".into(),
                ],
                &[],
                || Ok(()),
                || crate::inline_exec_supervisor::GenericExecMode::Supervised,
            )
            .unwrap_err();

        assert!(matches!(error, BrokerOpError::Spawn { .. }), "{error}");
        assert!(
            error.to_string().contains("helper did not become ready"),
            "old helper was not rejected during readiness: {error}"
        );
        assert_eq!(
            std::fs::read_to_string(helper_arg).unwrap(),
            "--aethyme-inline-exec-supervisor-v4"
        );
        assert!(!marker.exists(), "the command ran with an old v1 helper");
    }

    #[test]
    fn public_guarded_exec_uses_supervisor_without_a_controlling_terminal() {
        const CHILD_MODE: &str = "AETHYME_TEST_GUARDED_EXEC_NO_CONTROLLING_TERMINAL_CHILD";
        if std::env::var_os(CHILD_MODE).is_none() {
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "broker::leases::generic_guarded_exec_tests::public_guarded_exec_uses_supervisor_without_a_controlling_terminal",
                    "--nocapture",
                    "--quiet",
                ])
                .env(CHILD_MODE, "1")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "detached child failed with {}:\nstdout:\n{}\nstderr:\n{}",
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                String::from_utf8_lossy(&output.stdout)
                    .contains("test result: ok. 1 passed; 0 failed"),
                "detached child did not execute exactly one test:\n{}",
                String::from_utf8_lossy(&output.stdout)
            );
            return;
        }

        // The isolated child is not a process-group leader, so setsid creates
        // a new session with no controlling terminal before the public call.
        // SAFETY: This detached child is not a process-group leader; `setsid`
        // takes no pointers and changes only this child process's session.
        let session_id = unsafe { libc::setsid() };
        // SAFETY: `getpid` has no pointer or memory-safety preconditions.
        assert_eq!(session_id, unsafe { libc::getpid() });
        let terminal_error = std::fs::File::open("/dev/tty").unwrap_err();
        assert_eq!(terminal_error.raw_os_error(), Some(libc::ENXIO));

        use std::os::unix::fs::PermissionsExt as _;
        let (_repository, _storage, mut broker) = fixture();
        let session = broker
            .start_worktree("public guarded exec selector", None)
            .unwrap();
        let wrong_helper = tempfile::tempdir().unwrap();
        let executable = wrong_helper.path().join("not-aethyme-helper");
        std::fs::write(&executable, "#!/bin/sh\nexit 0\n").unwrap();
        let mut permissions = std::fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&executable, permissions).unwrap();
        let mut broker = broker
            .with_agent_supervisor_executable(&executable)
            .unwrap();
        let marker = Path::new(&session.worktree_path).join("production-selector-sentinel");

        let result = broker.guarded_exec(
            session.id,
            &[
                "/bin/sh".into(),
                "-c".into(),
                "printf launched > production-selector-sentinel".into(),
            ],
        );

        assert!(
            !marker.exists(),
            "public guarded exec bypassed helper supervision"
        );
        let error = result.expect_err("public guarded exec accepted the incompatible helper");
        assert!(matches!(error, BrokerOpError::Spawn { .. }), "{error}");
        assert!(
            error.to_string().contains("helper did not become ready"),
            "public call did not reject the incompatible helper: {error}"
        );
    }

    #[test]
    fn supervisor_outcomes_map_to_typed_errors() {
        let command = vec!["command".to_owned()];
        let outcome = map_guarded_exec_supervisor_error(
            42,
            &command,
            crate::inline_exec_supervisor::InlineExecError::CommandOutcomeUnknown(
                "lost result".into(),
            ),
        );
        assert!(matches!(
            outcome,
            BrokerOpError::GuardedExecOutcomeUnknown { session_id: 42, .. }
        ));
        let after_dispatch = map_guarded_exec_supervisor_error(
            42,
            &command,
            crate::inline_exec_supervisor::InlineExecError::OperationAfterDispatch(
                BrokerOpError::MissingExecCommand,
            ),
        );
        assert!(matches!(
            after_dispatch,
            BrokerOpError::GuardedExecOutcomeUnknown { session_id: 42, reason }
                if reason.contains("after command dispatch")
        ));
        let cleanup = map_guarded_exec_supervisor_error(
            42,
            &command,
            crate::inline_exec_supervisor::InlineExecError::CleanupUnknown(
                "writer may remain".into(),
            ),
        );
        assert!(matches!(
            cleanup,
            BrokerOpError::GuardedExecCleanupUnknown { session_id: 42, .. }
        ));

        let preparation_unknown = map_preparation_exec_supervisor_error(
            42,
            &command,
            crate::inline_exec_supervisor::InlineExecError::OperationAfterDispatch(
                BrokerOpError::MissingExecCommand,
            ),
        );
        assert!(matches!(
            preparation_unknown,
            BrokerOpError::Preparation(crate::PreparationError::CommandOutcomeUnknown {
                session_id: 42,
                reason
            }) if reason.contains("after command dispatch")
        ));

        let setup = map_preparation_exec_supervisor_error(
            42,
            &command,
            crate::inline_exec_supervisor::InlineExecError::Setup(std::io::Error::other(
                "helper setup failed",
            )),
        );
        assert!(matches!(
            setup,
            BrokerOpError::Preparation(crate::PreparationError::SupervisorUnavailable {
                reason
            }) if reason.contains("helper setup failed")
        ));
        let command_start = map_preparation_exec_supervisor_error(
            42,
            &command,
            crate::inline_exec_supervisor::InlineExecError::CommandStart(std::io::Error::other(
                "command start failed",
            )),
        );
        assert!(matches!(
            command_start,
            BrokerOpError::Spawn { command: ref name, .. } if name == "command"
        ));
    }

    /// The recheck under the claims answers for HEAD itself; later looks at
    /// HEAD do not stand in for it.
    #[test]
    fn a_commit_after_the_proof_declines_it_as_moved() {
        let (repository, _storage, mut broker) = fixture();
        let session = landed_by_pull_request(
            &mut broker,
            repository.path(),
            "moved after the proof",
            aethyme_testkit::MergeStyle::MergeCommit,
        );
        let worktree = PathBuf::from(&session.worktree_path);
        let checkout = crate::git::GitRepo::discover(&worktree).unwrap();
        let proof = LandedProof {
            head: checkout.head_commit().unwrap(),
            upstream_tip: broker.repo_handle().upstream_default().unwrap().1,
            evidence: "ancestry",
            memoized: false,
        };
        assert_eq!(
            broker.landed_proof_still_holds(&session, &proof, None, None),
            None,
            "the proof holds before the commit"
        );

        std::fs::write(worktree.join("late.txt"), "late work\n").unwrap();
        git(&worktree, &["add", "late.txt"]);
        git(&worktree, &["commit", "-qm", "late work"]);
        let late = checkout.head_commit().unwrap();

        assert_eq!(
            broker.landed_proof_still_holds(&session, &proof, None, None),
            Some(LandedSessionDecline::MovedBeforeClose),
            "a moved HEAD voids the proof"
        );
        assert_eq!(checkout.head_commit().unwrap(), late);
        assert!(worktree.join("late.txt").is_file());
    }
}

#[cfg(test)]
mod active_lease_path_index_tests {
    use super::{holder_has_overlapping_active_lease, index_active_lease_paths_by_holder};

    #[test]
    fn indexed_holder_checks_match_linear_overlap_for_all_paths() {
        let leases = [
            (10, "src/lib.rs"),
            (10, "src/lib.rs"), // Duplicate rows preserve the any-match result.
            (10, "generated/"),
            (20, "src/"),
            (30, "assets/icon.svg"),
        ];
        let indexed = index_active_lease_paths_by_holder(leases.iter().copied());
        let probes = [
            (10, "src/lib.rs", true),
            (10, "generated/child.rs", true),
            (20, "src/lib.rs", true),
            (10, "src/", true),
            (10, "src/sibling.rs", false),
            (10, "generated-sibling/a", false),
            // Another holder's exact lease must not satisfy this query.
            (30, "src/lib.rs", false),
            (10, "assets/icon.svg", false),
            (30, "assets/icon.svg", true),
            (99, "generated/child.rs", false),
        ];

        for (holder, path, expected) in probes {
            let linear = leases.iter().any(|(lease_holder, lease_path)| {
                *lease_holder == holder && crate::leases::paths_overlap(path, lease_path)
            });
            let actual = holder_has_overlapping_active_lease(&indexed, holder, path);
            assert_eq!(
                linear, expected,
                "linear result for holder {holder} and {path}"
            );
            assert_eq!(
                actual, linear,
                "indexed result for holder {holder} and {path}"
            );
        }
    }
}
