//! The serialized shape of `broker status`.

use super::*;

#[derive(Debug, Clone, serde::Serialize)]
pub struct StatusQueueHistory {
    pub schema_version: u32,
    pub terminal_counts: Vec<crate::MergeQueueStatusCount>,
    pub command: String,
}

/// One unresolved coordinated write operation, as status reports it.
///
/// Deliberately not named `queue`: `StatusView::queue` is the merge queue, and
/// a reporter checking status for a stuck operation found that field, read it
/// as authoritative, and concluded nothing was pending (issue #147).
#[derive(Debug, Clone, serde::Serialize)]
pub struct PendingOperationView {
    pub id: i64,
    pub session_id: i64,
    pub provider: String,
    pub repository: String,
    pub scope: String,
    pub status: String,
    pub pid: i64,
    /// Seconds since the record was created.
    pub elapsed_seconds: u64,
    /// True for the operation actually holding its repository's write lock.
    pub holding_lock: bool,
    /// The operation this one is parked behind, when it is not the holder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_by: Option<i64>,
    /// Freshness and last meaningful progress for a running holder. Keeping
    /// this beside the role lets a status reader distinguish work from a
    /// live process that has stopped making progress.
    pub liveness: crate::operations::OperationLivenessView,
}

/// What prompts a collaboration-fence check (#660); see
/// `Broker::collaboration_fence_state`.
pub(crate) enum FenceTrigger<'a> {
    /// A broker open or unresolved caller read: check the fetched default
    /// branch because only committed policy can raise the compatibility fence.
    Open,
    /// A caller that already loaded the repository config (text, source).
    Config(Option<&'a (String, &'static str)>),
}

/// Additional recorded data used only by compact presentation. Keeping this
/// separate preserves the established full and summary JSON contracts.
#[derive(Debug)]
pub(crate) struct RoutineStatusContext {
    pub session_contexts: Vec<(i64, String)>,
    pub collaboration_fence: Option<crate::CollaborationFence>,
    pub lease_release_requests: Vec<crate::lease_requests::LeaseReleaseRequest>,
    pub coordinated_operations: Vec<PendingOperationView>,
}

/// Everything `broker status` renders, in one serializable shape.
#[derive(Debug, serde::Serialize)]
pub struct StatusView {
    pub deferred_checks: Vec<String>,
    pub leases_refreshed_at_ms: Option<i64>,
    pub leases_refreshed: bool,
    pub phase_timings_ms: std::collections::BTreeMap<String, u64>,
    pub summary: StatusSummary,
    pub advice: Vec<StatusAdvice>,
    /// Durable, non-blocking advisories that remain outstanding.
    pub outstanding_advisories: Vec<crate::Advisory>,
    /// Content-free shown-to-action correlation summary.
    pub advisory_delivery: crate::AdvisoryDeliverySummary,
    /// Promoted entry paths whose publication has not yet been proven.
    pub outstanding_entry_exposures: Vec<crate::EntryPathExposure>,
    /// `broker.db`'s compatibility floor raised because this repository
    /// requires collaboration capture (#660); absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collaboration_fence: Option<crate::CollaborationFence>,
    pub agents: Vec<AgentView>,
    pub leases: Vec<crate::Lease>,
    /// Liveness of each lease in `leases`, bound to its holder process (#360).
    pub lease_liveness: Vec<crate::lease_liveness::LeaseLivenessView>,
    /// Lease release requests still pending, or resolved in the last day (#359).
    pub lease_release_requests: Vec<crate::lease_requests::LeaseReleaseRequest>,
    pub overlaps: Vec<crate::leases::Overlap>,
    /// `overlaps` grouped by session pair and ranked: pairs whose edits Git
    /// says would conflict first. Classified at the last lease refresh.
    pub overlap_pairs: Vec<crate::OverlapPair>,
    /// Collisions between what live sessions say they will work on, which a
    /// path comparison cannot see until both sides have already edited.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope_overlaps: Vec<crate::ScopeOverlap>,
    /// Total eligible advisory pairs and explicit truncation when K5 is enabled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope_overlap_summary: Option<serde_json::Value>,
    /// Named operations a live session declared it is driving (`ownership`).
    pub ownership_claims: Vec<crate::OwnershipClaimView>,
    pub promoted_conflicts: Vec<PromotedConflict>,
    /// Unresolved coordinated write operations, across every repository.
    /// Separate from `queue`, which is the merge queue.
    pub coordinated_operations: Vec<PendingOperationView>,
    /// Live/pending/conflicted rows only. Terminal history is paginated.
    pub queue: Vec<crate::types::MergeQueueEntry>,
    pub queue_history: StatusQueueHistory,
    pub integration_branch: String,
    pub integration_head: String,
    pub main_head: String,
    /// Ref the integration lead is counted against, named so the number
    /// is never read against the wrong baseline.
    pub publication_baseline_ref: String,
    pub publication_baseline_head: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_head: Option<String>,
    /// Commits reachable from local main but not the fetched upstream.
    pub main_ahead_upstream_commits: u64,
    /// Commits reachable from the fetched upstream but not local main.
    pub main_behind_upstream_commits: u64,
    /// Conclusive, read-only classification when integration does not
    /// contain the currently fetched upstream.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub integration_reconciliation: Option<crate::IntegrationDriftAssessment>,
    pub cleanup_retention: CleanupRetention,
    /// Reviews a provider refused and nothing has re-asked for since.
    pub review_refusals: Vec<ReviewRefusalView>,
    /// Every current blocker across the broker's stores, each with the one
    /// command that clears it (`aethyme broker blockers`).
    pub blockers: Vec<crate::Blocker>,
    /// Stores the blocker collection could not read, so an empty `blockers`
    /// is never mistaken for a complete answer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocker_sources_unavailable: Vec<crate::BlockerSourceError>,
    /// Committed work only this machine holds: live sessions' unpushed
    /// commits and integration commits upstream lacks. Omitted when empty.
    #[serde(skip_serializing_if = "crate::UnpushedWorkReport::is_empty")]
    pub unpushed_work: crate::UnpushedWorkReport,
    /// `broker submit` runs in progress, with phase, queue position and last
    /// progress, so a waiting submit can be told from a stuck one. Omitted
    /// when none is running.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub in_flight_submits: Vec<crate::InFlightSubmit>,
    /// Processes blocked on a contested broker lock or lease right now: what
    /// they wait for, behind whom, and for how long (#494). Omitted when
    /// nobody waits.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub waiters: Vec<crate::CurrentWaiter>,
    /// Landed-session retirement from the last automatic-maintenance report:
    /// sessions judged, closed, and kept per reason, with the retirement
    /// cursor. Omitted until that lane has judged a session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub landed_session_retirement: Option<crate::LandedSessionRetirementView>,
    /// The background worker's last capacity removal slice (meta key
    /// `auto_cleanup.capacity_removal`): outcome, counts per keep code, top
    /// ignored blockers with their config line, lap position and timings.
    /// Omitted until a slice has run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capacity_removal: Option<crate::CapacityRemovalSlice>,
    /// The primary checkout's sync state as the last attempt recorded it:
    /// branch, commits behind and ahead, last sync and attempt times, and
    /// why it was held. Omitted until an attempt has been recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub main_checkout: Option<crate::MainCheckoutStatus>,
    /// Session churn (checkout lifecycle phase 6): per-day counts of new
    /// starts, reuse hits, duplicate-candidate starts and no-work inline
    /// retirements, with the time starts spent preparing checkouts. Omitted
    /// until the first event.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_churn: Option<crate::SessionChurnView>,
}

/// How many refused reviews `broker status` carries.
///
/// `broker status` is mandated as every session's first command, so its cost
/// is a tax on every agent (#182). The newest refusals are the ones an
/// operator can still act on; `aethyme broker review ledger` has the rest.
pub(super) const REVIEW_REFUSAL_STATUS_LIMIT: usize = 20;

/// One refused review, with the cause stated rather than reconstructed.
///
/// #173: a provider refusal was discarded, so `pending or stale: Security
/// Review` was all an operator ever saw -- the same row a review that was
/// never requested produces, and the same row one still running produces.
/// Ten pull requests in `Aeptus/mockup` sat unmergeable for roughly 48 hours
/// on 2026-09-11 because the difference was only ever found by inference.
///
/// [`Self::class`] says whether waiting helps. [`Self::text`] is what the
/// provider actually said, kept beside the classification rather than
/// replaced by it: the scrape misfires whenever a provider rewords a message,
/// and a misfire must cost precision, never the evidence.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ReviewRefusalView {
    pub repository: String,
    pub pull_request: i64,
    pub review_type: String,
    pub head_commit: String,
    pub class: crate::RefusalClass,
    pub text: String,
    /// When the row was moved to `abandoned` -- the moment of the refusal.
    pub refused_at: i64,
}

/// The two fields an agent needs before it starts work, without the
/// per-session diff that dominates the cost of the full view.
///
/// `CLAUDE.md` in a consuming repository mandates `broker status` as the first
/// step of every session, which makes its cost a tax on every agent. The
/// expensive part is recomputing implicit leases: that walks each live
/// session's worktree with two git subprocesses, so it scales with accumulated
/// worktree state rather than with anything the caller asked for -- worst
/// exactly when a fleet is busiest. A reporter measured 2m54s at 19 live
/// sessions, of which only 6.2s was user time (#182).
///
/// This is also small enough to truncate safely. The full document was 377867
/// bytes in that report, so piping it through `head` is a well-founded reflex
/// that silently yields unparseable JSON.
#[derive(Debug, serde::Serialize)]
pub struct StatusBrief {
    pub deferred_checks: Vec<String>,
    pub leases_refreshed_at_ms: Option<i64>,
    pub phase_timings_ms: std::collections::BTreeMap<String, u64>,
    pub summary: StatusSummary,
    pub advice: Vec<StatusAdvice>,
    /// Always false, and serialized rather than implied: `overlap_count` and
    /// `dirty_sessions` here are as of the last refresh by any command, not as
    /// of this call. A caller that needs current lease truth wants the full
    /// view, and should be able to see which one it got.
    pub leases_refreshed: bool,
    /// Same as the full view's `waiters`: read from per-wait records, never
    /// from the database, so it costs a directory listing.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub waiters: Vec<crate::CurrentWaiter>,
    /// Same as the full view's `main_checkout`: one meta read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub main_checkout: Option<crate::MainCheckoutStatus>,
    /// Same as the full view's `session_churn`: one meta read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_churn: Option<crate::SessionChurnView>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct StatusSummary {
    pub message: String,
    pub live_sessions: usize,
    pub active_sessions: usize,
    pub idle_sessions: usize,
    pub stale_sessions: usize,
    pub dirty_sessions: usize,
    pub overlap_count: usize,
    pub promoted_conflict_count: usize,
    /// Relation to `baseline_ref`, the published branch -- not to the local
    /// checkout.
    pub integration_relation: StatusIntegrationRelation,
    pub integration_ahead_main_commits: u64,
    pub integration_head: String,
    pub baseline_ref: String,
    pub baseline_head: String,
    /// The main checkout's HEAD and integration's lead over it (#374). After a local fast-forward that has not been pushed, this is 0
    /// while `integration_ahead_main_commits` still counts the unpublished
    /// commits.
    pub main_head: String,
    pub integration_ahead_local_main_commits: u64,
    pub may_move_integration: bool,
    pub commands: Vec<String>,
}

/// Where integration stands against the published baseline and against the
/// local checkout, as one snapshot for the summary.
#[derive(Debug, Clone)]
pub(super) struct SummaryIntegration {
    pub(super) branch: String,
    pub(super) head: String,
    pub(super) baseline_ref: String,
    pub(super) baseline_head: String,
    pub(super) relation: StatusIntegrationRelation,
    pub(super) ahead_baseline_commits: u64,
    pub(super) main_head: String,
    pub(super) main_is_ancestor: bool,
    pub(super) ahead_main_commits: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusIntegrationRelation {
    NotChecked,
    CurrentWithMain,
    AheadOfMain,
    DivergedFromMain,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct IntegrationLiveSession {
    pub id: i64,
    pub status: SessionStatus,
    pub branch: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
}

/// Advisory context when integration may move after this command exits.
#[derive(Debug, Clone, serde::Serialize)]
pub struct IntegrationMovementNotice {
    pub branch: String,
    pub head: String,
    pub live_sessions: Vec<IntegrationLiveSession>,
    pub message: String,
    pub commands: Vec<String>,
}

/// Operator guidance derived from `broker status` facts. This is
/// deliberately local and deterministic: no model-generated prose, no
/// hidden lookups, and no state mutation.
#[derive(Debug, Clone, serde::Serialize)]
pub struct StatusAdvice {
    pub id: &'static str,
    pub severity: StatusAdviceSeverity,
    pub reason: &'static str,
    pub summary: String,
    pub session_id: Option<i64>,
    pub queue_entry_id: Option<i64>,
    pub evidence: Vec<String>,
    pub commands: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StatusAdviceSeverity {
    Blocked,
    Warning,
    Notice,
    Info,
}

impl StatusAdviceSeverity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Blocked => "blocked",
            Self::Warning => "warning",
            Self::Notice => "notice",
            Self::Info => "info",
        }
    }
}

/// A live session lease overlapping work that has already promoted to the
/// local integration branch but has not necessarily reached main. Separate
/// from live/live lease overlaps: the blocking work may belong to a closed
/// session whose leases were correctly purged.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
pub struct PromotedConflict {
    pub session_id: i64,
    pub path: String,
    pub session_path: String,
    pub promoted_path: String,
}
