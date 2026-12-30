//! The error type of the broker operations.

use super::*;

#[derive(Debug, thiserror::Error)]
pub enum BrokerOpError {
    #[error("invalid captured broker storage context: {reason}")]
    InvalidStorageContext { reason: Box<str> },
    /// The repository opted into the push lane and the session holds commits
    /// no remote has, so closing it would leave the only copy in a worktree
    /// the broker is about to stop tracking.
    #[error(
        "session {session_id} has {unpushed_commits} commit(s) on no remote ({branch} at {head}); \
         push them with `aethyme broker push --session {session_id}`, or close anyway with \
         `--abandon --reason \"<why>\"`"
    )]
    UnpushedSessionWork {
        session_id: i64,
        branch: String,
        head: String,
        unpushed_commits: u32,
    },
    /// Closing now would release what a submission or gate still relies on.
    #[error(
        "session {session_id} was not closed: {running} still running for it; wait for that to \
         end, then run `aethyme broker finish close --session {session_id} --abandon --reason \
         \"<why>\"` again"
    )]
    AbandonWhileWorkRuns { session_id: i64, running: String },
    /// Another live agent process holds the session (#393).
    #[error(
        "session {session_id} is held by another live agent process: pid {holder_pid} \
         ({holder_command}){holder_context} (the session holder, not a path lease; \
         read-only commands are never refused). Run this from that agent, or pass `--take-over` \
         to move the session to this agent; the transfer is recorded as a \
         `session.holder_bound` event"
    )]
    SessionHeldByAnotherAgent {
        session_id: i64,
        holder_pid: i64,
        holder_command: String,
        /// `, agent <identity>, tab <name>` for whichever are recorded.
        holder_context: String,
    },
    #[error("main reconciliation is unavailable: {reason}")]
    MainReconcileUnavailable { reason: String },
    /// Representation asks a different question from reconciliation -- whether
    /// a session's work is already on the default branch -- so its refusals
    /// must not read as a default-branch failure.
    #[error("representation cannot be decided: {reason}")]
    RepresentationUnavailable { reason: String },

    /// An identical command from the same session is still pending. Queueing a
    /// second one would fire it against state the first already changed.
    #[error(
        "session already has an identical {status} coordinated operation {operation_id} pending; \
         current liveness: {liveness}; wait for it to finish or reconcile it rather than queueing a duplicate"
    )]
    DuplicatePendingOperation {
        operation_id: i64,
        status: &'static str,
        liveness: String,
    },
    /// The caller bounded its patience and the lock did not free in time.
    #[error(
        "repository {repository} write lock is busy ({waited}; caller operation {operation_id} did not start): {holder}"
    )]
    CoordinatedLockBusy {
        repository: String,
        holder: String,
        waited: String,
        operation_id: i64,
    },
    /// Admission spent its whole budget before it held the repository lane.
    ///
    /// Distinct from [`BrokerOpError::CoordinatedLockBusy`] on purpose: that one
    /// names a holder the caller can go look at, this one says the caller's own
    /// preparation ran out of time. Conflating them would send an operator
    /// hunting for a lock holder that never existed (#219).
    #[error(
        "admission for {repository} exceeded its {budget} budget while {stage}; nothing was queued and nothing ran -- retry, or allow more time with --queue-timeout"
    )]
    AdmissionTimedOut {
        repository: String,
        stage: String,
        budget: String,
    },
    /// Git-backed preparation for an explicit lease claim did not finish
    /// within its bounded budget. The deadline is checked before the explicit
    /// claim transaction, so this request did not record a new claim.
    #[error(
        "lease claim preparation timed out with a {budget_ms} ms budget; no explicit lease claim was recorded by this request"
    )]
    LeaseClaimPreparationTimedOut { budget_ms: u64 },
    /// A coordinated child was already running when its bounded operation
    /// budget expired. Remote writes are stored as `outcome_unknown` and use
    /// the durable recovery error below; this variant is for read-only and
    /// local commands whose timeout cannot have changed remote state.
    #[error(
        "coordinated {provider} operation {operation_id} for {repository} exceeded its {budget} budget while {stage}; inspect the recorded operation before retrying"
    )]
    CoordinatedOperationTimedOut {
        provider: &'static str,
        operation_id: i64,
        repository: String,
        stage: String,
        budget: String,
    },
    /// A Git trace proves the child was stopped before the pre-push hook
    /// returned and before any update was sent.
    #[error(
        "coordinated git push {operation_id} for {repository} exceeded its {budget} budget in the pre-push hook; no update was sent"
    )]
    PrePushHookTimedOut {
        operation_id: i64,
        repository: String,
        budget: String,
    },
    /// A read-only operation got no answer within its budget. It changed
    /// nothing, so unlike a timed-out write it needs no reconciliation; the
    /// phase split says whether the broker or the provider spent the time
    /// (#555).
    #[error(
        "read-only operation {operation_id} for {repository} got no answer within its {budget} budget: {} preparing, then {} waiting for `{provider}` to respond; it changed nothing, so retry it, or allow more time with --queue-timeout <seconds>",
        crate::operations::humanize_ms(*preparation_ms),
        crate::operations::humanize_ms(*provider_wait_ms)
    )]
    ReadOperationTimedOut {
        provider: &'static str,
        operation_id: i64,
        repository: String,
        budget: String,
        preparation_ms: u64,
        provider_wait_ms: u64,
    },

    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    GithubTarget(#[from] crate::GithubTargetError),
    #[error(transparent)]
    Store(#[from] BrokerError),
    #[error(transparent)]
    Pr(#[from] crate::pr::PrError),
    #[error(transparent)]
    PullRequestWatch(#[from] crate::PullRequestWatchError),
    #[error(transparent)]
    Delivery(#[from] crate::DeliveryError),
    #[error("graph impact request invalid: {reason}")]
    GraphImpactInvalid { reason: String },
    #[error(transparent)]
    Preparation(#[from] crate::PreparationError),
    #[error(transparent)]
    RemoteTarget(#[from] crate::RemoteTargetError),
    #[error(transparent)]
    HostOperation(#[from] crate::HostOperationError),
    #[error("review lifecycle: {reason}")]
    ReviewLifecycle { reason: String },
    #[error("no configured gate named {name:?}")]
    UnknownGate { name: String },
    /// Repository-defined gate or prepare commands whose exact policy no human
    /// on this machine has approved. Nothing was run.
    #[error(
        "refusing to run repository-defined commands: the gate policy of {repository} \
         (sha256 {policy_sha256}) {state}. Gate and prepare commands come from the repository \
         and run as you, so a human must review and approve them on this machine: \
         {trust_command}"
    )]
    GatePolicyUntrusted {
        repository: String,
        policy_sha256: String,
        state: &'static str,
        trust_command: String,
    },
    #[error("refusing to clean session {id}: {reason} (use --force to discard)")]
    DirtyWorktree { id: i64, reason: String },
    /// The checkout's artifact-use protocol retained it. Its markers stand for
    /// producers whose descendants may still be writing, so a discard request
    /// cannot settle them; the reason names what can.
    #[error("refusing to clean session {id}: {reason} (--force does not override this)")]
    CleanupArtifactUseRetained { id: i64, reason: String },
    #[error(
        "refusing to clean session {id}: physical cleanup requires a closed, not-yet-cleaned session; current state is {state} (--force does not override this)"
    )]
    CleanupSessionNotTerminal { id: i64, state: String },
    #[error(
        "refusing to clean session {id}: its worktree {path} is the checkout of live session \
         {live_id}; finish that session first (--force does not override this)"
    )]
    WorktreeInUseByLiveSession { id: i64, live_id: i64, path: String },
    #[error("bulk cleanup confirmation must be a full SHA-256 digest")]
    CleanupConfirmationNotSha256,
    #[error("invalid cleanup batch scope")]
    CleanupInvalidScope,
    /// The freshly computed digest is deliberately withheld: it is an opaque
    /// token whose only use is to be pasted back, and pasting it confirms a plan
    /// nobody read (issue #142).
    #[error(
        "the reviewed cleanup plan no longer matches current state, so nothing was removed; \
         review a new plan with `aethyme broker finish cleanup --all-cleaned` and confirm the digest \
         it prints (the digest passed, {actual}, is stale)"
    )]
    CleanupConfirmationMismatch { actual: String },
    #[error("cannot resolve session {id}: {reason}")]
    CleanupResolveRefused { id: i64, reason: String },
    #[error("cleanup resolve confirmation must be a full SHA-256 digest")]
    CleanupResolveConfirmationNotSha256,
    /// See [`BrokerOpError::CleanupConfirmationMismatch`] for why no digest is
    /// offered here (issue #142).
    #[error(
        "the reviewed resolve plan for session {id} no longer matches its worktree, so nothing \
         was archived or removed; review a new plan with `aethyme broker finish cleanup resolve \
         {id} --archive` and confirm the digest it prints (the digest passed, {actual}, is stale)"
    )]
    CleanupResolveConfirmationMismatch { id: i64, actual: String },
    /// Building a candidate could not read or name its source (#663).
    #[error("candidate source ({code}): {0}", code = .0.code())]
    CandidateSource(crate::collaboration_archive::ArchiveError),
    #[error(
        "the recovery archive for session {id} failed verification, so its worktree was left in \
         place: {reason} (incomplete archive: {path})"
    )]
    RecoveryArchiveUnverified {
        id: i64,
        path: String,
        reason: String,
    },
    #[error("GC confirmation must be a full SHA-256 digest")]
    GcConfirmationNotSha256,
    /// The reviewed plan no longer describes current state. The freshly computed
    /// digest is deliberately not offered as a value to pass: confirming a plan
    /// nobody reviewed is exactly what this pair exists to prevent (issue #140).
    #[error(
        "the reviewed GC plan no longer matches current state, so nothing was applied; \
         review a new plan with `aethyme broker gc plan` and confirm the digest it prints \
         (the digest passed, {actual}, is stale)"
    )]
    GcConfirmationMismatch { actual: String },
    /// A partially applied run is recorded in the journal and must be finished
    /// with its own digest. No fresh plan can reproduce it, so directing the
    /// operator to re-plan here would loop them (issue #140).
    #[error(
        "an interrupted GC run is pending and must be resumed on its own plan: confirm \
         {expected}, not {actual}. `aethyme broker gc plan` cannot reproduce that digest \
         because it belongs to the partially applied run recorded in \
         .aethyme/gc-journal.json; inspect it with `aethyme broker status doctor`"
    )]
    GcResumeConfirmationMismatch { expected: String, actual: String },
    #[error(
        "GC abandonment confirmation does not match the pending journal: expected {expected}, got {actual}; nothing was changed"
    )]
    GcAbandonConfirmationMismatch { expected: String, actual: String },
    #[error("GC journal cannot be abandoned: {reason}")]
    GcJournalAbandonRefused { reason: String },
    #[error("GC is already running under process {pid}; wait or inspect .aethyme/gc.lock")]
    GcLocked { pid: String },
    #[error("automatic cleanup cursor changed concurrently; this candidate plan was not returned")]
    AutoCleanupCursorChanged,
    #[error("GC recovery journal is invalid: {reason}")]
    InvalidGcJournal { reason: String },
    #[error(
        "GC journal {digest} could not be resumed: {reason}. Open-time resume leaves this \
         journal alone for {retry_after_minutes} minutes unless it changes. Finish it with \
         `aethyme broker gc apply --confirm {digest}`, or archive it without removing \
         anything with `aethyme broker gc abandon --confirm {digest}` and review a fresh \
         `aethyme broker gc plan`"
    )]
    GcJournalResumeFailed {
        digest: String,
        reason: String,
        retry_after_minutes: i64,
    },
    #[error(
        "repair paused during rebase for session {id} onto {base}: {message}\n\
         Resolve conflicts in the session worktree, then run \
         `GIT_EDITOR=true git rebase --continue` and resubmit."
    )]
    RepairRebaseFailed {
        id: i64,
        base: String,
        message: String,
    },
    #[error(
        "refusing automatic repair for session {id}: {reason}\n\
         Commits requiring preservation or review:\n{commits}\n\
         Preservation-first recovery (do not reset before step 1):\n{guidance}"
    )]
    UnsafeRepairPlan {
        id: i64,
        reason: String,
        commits: String,
        guidance: String,
    },
    #[error(
        "broker repair is not applicable to session {id}: no conflicted submission or promoted-path conflict was found; repair does not rewrite checkpoint divergence\nnext: aethyme broker advanced checkpoint plan --session {id}"
    )]
    RepairNotApplicable { id: i64 },
    #[error("session checkpoint recovery is not safe: {reasons}")]
    UnsafeCheckpointRecovery { reasons: String },
    #[error("session checkpoint recovery confirmation must be a full SHA-256 digest")]
    CheckpointConfirmationNotSha256,
    /// See [`BrokerOpError::CleanupConfirmationMismatch`] for why no digest is
    /// offered here (issue #142).
    #[error(
        "the reviewed checkpoint recovery plan no longer matches current state, so nothing was \
         re-anchored; review a new plan with `aethyme broker advanced checkpoint plan --session <id>` \
         and confirm the digest it prints (the digest passed, {actual}, is stale)"
    )]
    CheckpointConfirmationMismatch { actual: String },
    #[error(
        "session checkpoint recovery ref {reference} already points to {actual}, expected {expected}"
    )]
    CheckpointPreservationRefConflict {
        reference: String,
        actual: String,
        expected: String,
    },
    #[error("cannot resolve upstream ref {upstream:?}; fetch it explicitly, then retry")]
    UpstreamRefNotFound { upstream: String },
    #[error("invalid integration reconciliation resolution file {path:?}: {reason}")]
    InvalidReconciliationResolution { path: String, reason: String },
    #[error("integration reconciliation failed and ref rollback also failed: {reason}")]
    ReconciliationRollbackFailed { reason: String },
    #[error(
        "cannot recover prepared reconciliation for {branch}: ref is {actual}, expected either old {old} or new {new}; inspect the ref and broker database before continuing"
    )]
    ReconciliationRecoveryRequired {
        branch: String,
        actual: String,
        old: String,
        new: String,
    },
    #[error("failed to spawn agent command {command:?}: {source}")]
    Spawn {
        command: String,
        source: std::io::Error,
    },
    #[error(
        "start-agent setup failed: {primary}; rollback was incomplete, so inspect the retained artifacts: {recovery:?}"
    )]
    StartAgentRollback {
        #[source]
        primary: Box<BrokerOpError>,
        recovery: Vec<String>,
    },
    #[error(
        "session {session_id} was registered for agent pid {pid}, but its start handshake failed: {reason}; the command was not released, and the session/worktree/log were retained for inspection ({worktree_path}; {log_path}){cleanup}"
    )]
    StartAgentRelease {
        session_id: i64,
        pid: u32,
        worktree_path: Box<str>,
        log_path: Box<str>,
        reason: String,
        cleanup: String,
    },
    #[error(
        "start-agent registration outcome is uncertain after {registration_error}; no command was released, and the gated process/artifacts were retained (pid {pid}, worktree {worktree_path}, log {log_path}){cleanup}"
    )]
    StartAgentRegistrationUncertain {
        registration_error: String,
        pid: u32,
        worktree_path: String,
        log_path: String,
        cleanup: String,
    },
    #[error("cannot select a safe base for broker start: {reason}")]
    StartBaseUnavailable { reason: String },
    #[error(
        "refusing an integration-tip worktree for pull-request review #{pull_request}; use the routed review adapter, which provisions a detached checkout at the exact PR head, or create and verify that checkout explicitly"
    )]
    ReviewRequiresPullRequestHead { pull_request: i64 },
    #[error("cannot prepare broker worktree root {path}: {reason}")]
    WorktreeRootUnavailable { path: PathBuf, reason: String },
    #[error("refusing nested broker worktree path {path}: it is inside linked worktree {owner}")]
    NestedWorktreePath { path: PathBuf, owner: PathBuf },
    #[error("cannot capture repository contract at {path}: {reason}")]
    RepositoryContract { path: String, reason: String },
    #[error("invalid lease path {path:?}: {reason}")]
    InvalidLeasePath { path: String, reason: String },
    #[error(
        "session {session_id} cannot claim {name:?}: {} holds it and is working (last active {}); coordinate first: aethyme broker advanced note send --session {session_id} --to-session {} --message \"…\"",
        crate::ownership::describe_holder(holder),
        crate::ownership::age_label(crate::clock::epoch_ms().saturating_sub(holder.last_active_at)) + " ago",
        holder.claim.session_id
    )]
    OwnershipClaimHeld {
        name: String,
        session_id: i64,
        holder: Box<crate::OwnershipClaimView>,
    },
    #[error("invalid ownership claim {name:?}: {reason}")]
    InvalidOwnershipClaim { name: String, reason: String },
    #[error("invalid advisory: {reason}")]
    InvalidAdvisory { reason: String },
    #[error("invalid broker note: {reason}")]
    InvalidSessionNote { reason: String },
    #[error("invalid owners request: {reason}")]
    InvalidOwnersRequest { reason: String },
    #[error(
        "session {session_id} cannot acknowledge note {note_id}, which belongs to session {recipient_session_id}"
    )]
    SessionNoteRecipientMismatch {
        session_id: i64,
        note_id: i64,
        recipient_session_id: i64,
    },
    #[error("cannot project broker advisories at {path}: {source}")]
    AdvisoryProjectionIo {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{summary}")]
    OwnershipViolation {
        summary: String,
        report: Box<OwnershipAuditReport>,
    },
    #[error("guarded exec requires a command after --")]
    MissingExecCommand,
    /// A requested execution deadline is enforceable only by the supervised
    /// process-group runner; legacy terminal execution is intentionally left
    /// unchanged and cannot promise descendant cleanup.
    #[error(
        "guarded exec timeout requires supervised execution for session {session_id}: {reason}"
    )]
    GuardedExecTimeoutRequiresSupervision { session_id: i64, reason: String },
    /// The command was dispatched to the supervised helper, but its final
    /// result could not be recovered. Cleanup was verified, but ownership audit
    /// was skipped because the command result is uncertain.
    #[error(
        "guarded exec outcome is unknown for session {session_id}: {reason}; ownership audit was skipped, inspect the worktree before retrying"
    )]
    GuardedExecOutcomeUnknown { session_id: i64, reason: String },
    /// The helper could not prove that all ordinary in-group writers stopped.
    /// The guarded ownership audit was skipped because a writer may remain.
    #[error(
        "guarded exec cleanup is unknown for session {session_id}: {reason}; ownership audit was skipped, inspect the worktree before retrying"
    )]
    GuardedExecCleanupUnknown { session_id: i64, reason: String },
    #[error("invalid coordinated operation: {reason}")]
    InvalidCoordinatedOperation { reason: String },
    /// Session ids are numbered per repository and resolved against the
    /// broker of the directory the command runs in, so the repository is
    /// named: "closed" is otherwise indistinguishable from "you meant the
    /// session with this id in a different repository".
    #[error(
        "session {session_id} of the broker at {repository_root} is closed and cannot authorize coordinated operations; start a new session with `aethyme broker start --task <text> --short-name <name>` or adopt an active worktree with `aethyme broker start --adopt --task <text> --short-name <name>`. Session ids are numbered per repository: if you meant a session of another repository, run the command from that repository's checkout"
    )]
    ClosedSessionOperation {
        session_id: i64,
        repository_root: String,
    },
    /// `--repo` names a repository none of the session worktree's remotes
    /// identify. The command would otherwise run under, and be journaled
    /// against, a session of an unrelated repository.
    #[error(
        "--repo {requested} does not match session {session_id}'s repository ({session_repositories}, from the remotes of {worktree}). Session ids are numbered per repository and resolved against the broker of the directory you run in: run the command from a checkout of {requested} (`cd <that checkout> && aethyme broker ...`) with a session of that repository's broker"
    )]
    SessionRepositoryMismatch {
        session_id: i64,
        requested: String,
        session_repositories: String,
        worktree: String,
    },
    /// `broker push` declined before anything was sent: the repository has
    /// not authorized session-branch pushes, the branch is not a session
    /// branch, or the remote holds work this session never pushed.
    #[error("broker push refused: {reason}")]
    SessionPushRefused { reason: String },
    #[error("broker commit refused: {reason}")]
    SessionCommitRefused { reason: String },
    #[error(
        "broker push {phase} failed (operation {operation_id}, {status}){}",
        if stderr.is_empty() { String::new() } else { format!(": {stderr}") }
    )]
    SessionPushFailed {
        phase: &'static str,
        operation_id: i64,
        status: &'static str,
        stderr: String,
    },
    #[error(
        "refusing to submit session {session_id}: checkout identity drifted from recorded branch {recorded_branch:?} at {expected_head:?} to branch {actual_branch:?} at {actual_head} (recorded branch tip {recorded_branch_head:?}); preserve its changes, restore the recorded checkout or close and re-adopt it under the actual branch, then retry"
    )]
    SessionCheckoutDrift {
        session_id: i64,
        recorded_branch: Box<str>,
        actual_branch: Box<str>,
        expected_head: Option<Box<str>>,
        actual_head: Box<str>,
        recorded_branch_head: Option<Box<str>>,
    },
    /// A required collaboration capture retained one commit and the session
    /// then moved, so submitting would integrate code that was never captured.
    #[error(
        "refusing to submit session {session_id}: its head moved from {captured} to {actual} after the required collaboration capture, so the captured commit is not the one that would be submitted; resubmit to capture and submit the current head"
    )]
    CapturedHeadMoved {
        session_id: i64,
        captured: Box<str>,
        actual: Box<str>,
    },
    #[error("session {session_id}'s branch {branch} does not exist in this repository")]
    SessionBranchMissing { session_id: i64, branch: String },
    /// Submit could not prove that its replay and base tree ran under the Git
    /// history view it read before them (a repository-wide write such as
    /// `git replace` may have changed it), even after one rebuild. Nothing was
    /// verified; rerunning submit plans and replays afresh.
    #[error(
        "refusing to verify session {session_id}: the Git history view may have changed while submit replayed it ({first_cause}; after one rebuild: {cause}), so the candidate tree may not be what the commits produce; nothing was verified -- rerun `aethyme broker submit --session {session_id}`"
    )]
    SubmissionHistoryViewMoved {
        session_id: i64,
        first_cause: &'static str,
        cause: &'static str,
    },
    /// `broker sync` declined before changing anything: the worktree is
    /// dirty or mid-operation, or there is no default branch to sync with.
    #[error("broker sync refused: {reason}")]
    SessionSyncRefused { reason: String },
    /// A lease release request, acknowledgement or decline the broker would
    /// not record: no other session holds the path, the request is not
    /// pending, or the caller is not its holder (#359).
    #[error("lease request refused: {reason}")]
    LeaseRequestRefused { reason: String },
    #[error("{recovery}")]
    CoordinatedOperationBlocked {
        repository: String,
        operation_id: i64,
        recovery: crate::UnknownOutcomeRecovery,
    },
    #[error("coordinated operation lock at {path}: {source}")]
    OperationIo {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to spawn coordinated {executable} command: {source}")]
    OperationSpawn {
        executable: String,
        source: std::io::Error,
    },
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("session {session_id} has no completed handoff")]
    HandoffNotFoundForSession { session_id: i64 },
    #[error("worktree {worktree:?} has no completed handoff")]
    HandoffNotFoundForWorktree { worktree: String },
    #[error("session.finished event {event_id} is invalid: {reason}")]
    InvalidHandoffEvent { event_id: i64, reason: String },
    #[error(transparent)]
    GateConfig(#[from] crate::gates::GateConfigError),
    #[error(transparent)]
    GraphIntegrityPolicy(#[from] crate::GraphIntegrityPolicyError),
    /// No broker path produces this since graph integrity became advice
    /// (#280); kept so library callers matching on it still compile.
    #[error(transparent)]
    GraphIntegrityRejected(#[from] crate::GraphIntegrityRejection),
    #[error(transparent)]
    RetentionConfig(#[from] crate::RetentionConfigError),
    #[error(transparent)]
    PrePush(#[from] crate::gates::PrePushValidationError),
    #[error("refusing submission for session {session_id}: unsafe submission plan: {reason}")]
    UnsafeSubmissionPlan { session_id: i64, reason: String },
    #[error(
        "refusing submission for session {session_id}: owned commit {commit} has {parent_count} parents; normalized replay supports only single-parent commits\naccepted checkpoint: {recorded_baseline}\nsession HEAD: {session_head}\npreserve the pending history before rewriting it:\n  git branch {recovery_branch} {session_head}\nthen review and flatten the owned tree change from the accepted checkpoint:\n  git reset --soft {recorded_baseline}\n  git commit\n  aethyme broker submit --session {session_id}"
    )]
    UnsupportedSubmissionCommit {
        session_id: i64,
        commit: String,
        parent_count: usize,
        recorded_baseline: String,
        session_head: String,
        recovery_branch: String,
    },
    #[error("ship queue entry {entry} was not found")]
    ShipEntryNotFound { entry: i64 },
    #[error("exposure reconciliation plan is unavailable: {reason}")]
    ExposurePlanUnavailable { reason: String },
    #[error("exposure reconciliation confirmation must be a full SHA-256 digest")]
    ExposureConfirmationNotSha256,
    /// See [`BrokerOpError::CleanupConfirmationMismatch`] for why no digest is
    /// offered here (issue #142).
    #[error(
        "the reviewed exposure reconciliation plan no longer matches current state, so nothing \
         was reconciled; review a new plan with `aethyme broker advanced exposures plan` and confirm \
         the digest it prints (the digest passed, {actual}, is stale)"
    )]
    ExposureConfirmationMismatch { actual: String },
    #[error("exposure reconciliation is unsafe: {reasons}")]
    ExposurePlanUnsafe { reasons: String },
    #[error(
        "exposure remote verification operation {operation_id} ended {status}; no lifecycle state changed"
    )]
    ExposureVerificationFailed {
        operation_id: i64,
        status: &'static str,
    },
    #[error(
        "remote default branch moved during exposure reconciliation: expected {expected}, observed {actual}; review a new plan"
    )]
    ExposureRemoteMoved { expected: String, actual: String },
    #[error("ship requires a promoted queue entry; entry {entry} is {status}")]
    ShipEntryNotPromoted { entry: i64, status: &'static str },
    #[error(
        "ship entry {entry} promotion {promotion} is not reachable from integration {integration} at {head}"
    )]
    ShipEntryNotOnIntegration {
        entry: i64,
        promotion: String,
        integration: String,
        head: String,
    },
    #[error("ship cannot resolve {what}: {reason}")]
    ShipPlanUnavailable { what: &'static str, reason: String },
    #[error("ship publication policy refused: {reason}. Next: {remediation}")]
    ShipPublicationPolicy { reason: String, remediation: String },
    #[error("ship delivery is unavailable: {reason}")]
    ShipDeliveryUnavailable { reason: String },
    #[error("ship confirmation must be the full 40-character integration SHA")]
    ShipConfirmationNotFullSha,
    /// Ship keeps both SHAs, unlike its siblings: they are inspectable with
    /// `git log` and are the artifact under review rather than a token standing
    /// in for one, so naming them aids diagnosis instead of short-circuiting it.
    /// The warning is explicit because this is the one lane that publishes
    /// (issue #142).
    #[error(
        "the publication prefix moved since the plan was reviewed: ship now proposes \
         {expected}, not the confirmed {actual}. Do not confirm {expected} without reading it \
         -- it publishes work you have not reviewed. Inspect the difference with \
         `git log --oneline {actual}..{expected}`, then plan the publication again"
    )]
    ShipConfirmationMismatch { expected: String, actual: String },
    #[error(
        "integration reconciliation apply requires --confirm {expected}; review the dry-run plan first"
    )]
    ReconciliationConfirmationRequired { expected: String },
    #[error("integration reconciliation confirmation must be a full 64-character SHA-256 digest")]
    ReconciliationConfirmationNotSha256,
    /// See [`BrokerOpError::CleanupConfirmationMismatch`] for why no digest is
    /// offered here (issue #142).
    #[error(
        "the reviewed integration reconciliation plan no longer matches current state, so \
         nothing was reconciled; review a new plan with \
         `aethyme broker advanced integration reconcile --upstream <ref> --dry-run` and confirm the \
         digest it prints (the digest passed, {actual}, is stale)"
    )]
    ReconciliationConfirmationMismatch { actual: String },
    #[error("ship cannot execute without a fetched remote base for {tracking_ref}")]
    ShipRemoteBaseUnavailable { tracking_ref: String },
    #[error(
        "ship remote moved since planning: expected {expected} at {remote_ref}, fetched {actual}"
    )]
    ShipRemoteMoved {
        remote_ref: String,
        expected: String,
        actual: String,
    },
    #[error(
        "ship would not fast-forward {remote_ref}: remote {remote_sha} is not an ancestor of confirmed integration {integration_sha}"
    )]
    ShipNonFastForward {
        remote_ref: String,
        remote_sha: String,
        integration_sha: String,
    },
    #[error("ship {phase} operation {operation_id} ended {status}")]
    ShipOperationFailed {
        phase: &'static str,
        operation_id: i64,
        status: &'static str,
    },
    #[error("ship verification failed for {remote_ref}: expected {expected}, observed {actual}")]
    ShipVerificationMismatch {
        remote_ref: String,
        expected: String,
        actual: String,
    },
    #[error("ship local-main synchronization is unsafe: {reason}")]
    ShipLocalMainUnsafe { reason: String },
    #[error(
        "remote {published_sha} was published, but local-main synchronization was refused after revalidation: {reason}"
    )]
    ShipLocalMainMovedAfterPublish {
        published_sha: String,
        reason: String,
    },
    #[error(
        "session {id} ({status}) already exists for this worktree{task}. Options:\n  \
         aethyme broker submit --session {id}        submit its committed work\n  \
         aethyme broker start --reuse --task \"...\" --short-name \"<name>\"   point it at a follow-up task\n  \
         aethyme broker finish --session {id}        close it; removes a broker-created checkout when safe\n  \
         aethyme broker finish close --session {id}  close it but keep the checkout on disk\n  \
         aethyme broker start --replace-stale --task \"...\" --short-name \"<name>\"   close it and register fresh"
    )]
    SessionExistsForWorktree {
        id: i64,
        status: &'static str,
        task: String,
    },
    #[error(
        "refusing to register a session on the main checkout {path}: work there lands on the \
         default branch before any gate runs. Start an isolated worktree instead:\n  \
         aethyme broker start --task \"...\" --short-name \"<name>\"\n\
         Pass --allow-main-checkout only if the operator confirmed it."
    )]
    AdoptMainCheckoutRefused { path: String },
    #[error("--sync-integration is valid only with adoption mode reuse")]
    ReuseSyncRequiresReuse,
    #[error("reuse synchronization requires a clean worktree; dirty paths: {paths:?}")]
    ReuseSyncDirty { paths: Vec<String> },
    #[error(
        "reuse synchronization requires a fast-forward, but session HEAD {session_head} is {relation} relative to integration HEAD {integration_head}"
    )]
    ReuseSyncNotFastForward {
        session_head: String,
        integration_head: String,
        relation: &'static str,
    },
    #[error(
        "reuse synchronization verification failed: expected HEAD {expected}, observed {actual}"
    )]
    ReuseSyncVerification { expected: String, actual: String },
}
