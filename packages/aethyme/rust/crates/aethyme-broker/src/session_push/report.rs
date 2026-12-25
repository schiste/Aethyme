//! What a session push reports and plans.

use super::*;

/// Where a session's branch stands relative to its remote, from local refs.
///
/// Read-only and never fetches, so it is as fresh as the last fetch or push.
/// `unpushed_commits` counts commits reachable from the branch that no
/// remote-tracking ref holds -- work that exists only on this machine.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SessionPushState {
    pub branch: String,
    pub head_oid: String,
    pub remote_oid: Option<String>,
    pub unpushed_commits: u32,
    pub oldest_unpushed_at_ms: Option<i64>,
}

/// The pull request `broker push --pr` found or opened.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SessionPullRequest {
    pub url: String,
    pub number: i64,
    pub state: String,
    /// True when this invocation created it.
    pub created: bool,
    /// The repository's CI workflows skip draft pull requests, so checks run
    /// only once it is marked ready. Known only for a pull request this
    /// invocation opened.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ci_skips_drafts: bool,
    /// The pull request is a draft. A review run on push skips drafts.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub draft: bool,
}

/// What `broker push` did.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SessionPushReport {
    pub session_id: i64,
    pub branch: String,
    pub remote: String,
    pub pushed_oid: String,
    /// The remote branch before this push, as this broker last knew it.
    pub previous_remote_oid: Option<String>,
    /// The remote branch as the push lock's remote read observed it just
    /// before Git ran (`None`: no branch there). Only meaningful when
    /// `pre_push_remote_observed` is true.
    pub pre_push_remote_oid: Option<String>,
    /// Whether the push lock's remote read ran and `pre_push_remote_oid` is
    /// what it saw.
    pub pre_push_remote_observed: bool,
    /// Exactly what the push sent, per destination ref.
    pub pushed_refs: Vec<crate::PushedRef>,
    /// Commits the push made available that no remote held before.
    pub commits_pushed: u32,
    /// Uncommitted entries left in the worktree; only commits are pushed.
    /// `uncommitted.modified + uncommitted.untracked_entries`: an untracked
    /// directory counts once, as `git status` shows it.
    pub uncommitted_files: u32,
    pub uncommitted: UncommittedCounts,
    pub pr: Option<SessionPullRequest>,
    /// Established or existing watch for this session; absent when disabled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_watch_id: Option<i64>,
    /// Observation failure after a successful remote push.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_watch_note: Option<String>,
    /// Open pull requests whose change overlaps this session's: same files,
    /// and whether the changed lines overlap or nearly touch. Advisory only.
    pub pr_overlaps: Vec<crate::PrOverlap>,
    /// Open pull requests whose change could not be read, so their overlap
    /// is unknown rather than absent.
    pub pr_overlaps_unknown: Vec<i64>,
    /// True when the open-PR listing was unavailable or incomplete, so no
    /// overlap conclusion could be drawn for the listing as a whole.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pr_overlap_listing_unavailable: bool,
    /// Other sessions that look like the same work: the same branch, the same
    /// open PR, or a task naming the same PR. Omitted when none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub duplicate_work: Vec<crate::DuplicateWork>,
    /// The pushed head compared with the default branch, fetched just before
    /// the comparison (or moments before by another broker command; see
    /// `default_branch_fetch_age_seconds`): how far behind it is and whether
    /// merging would conflict. `None` when Git could not answer. Advisory only.
    pub default_branch: Option<crate::DefaultBranchDrift>,
    /// Why `default_branch` is missing or may be stale, e.g. the fetch failed
    /// and the comparison used the last fetched copy.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_branch_note: Option<String>,
    /// Seconds since the default branch `default_branch` was measured
    /// against was last known current, when this push did not fetch: it
    /// reused a fetch another broker command made moments before, or (with
    /// `default_branch_fetch_skipped_unmoved`) its own remote read showed the
    /// default branch had not moved. Omitted when this push fetched itself.
    /// `AETHYME_PUSH_FETCH_REUSE=off` disables the reuse.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_branch_fetch_age_seconds: Option<u64>,
    /// Seconds since the open-PR listing `pr` was read from, when this push
    /// took its pull request from the listing its overlap check had just
    /// fetched instead of looking the branch up separately. Omitted when `pr`
    /// came from a lookup, from `--pr`, or is absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_lookup_listing_age_seconds: Option<u64>,
    /// True when this push did not fetch the default branch because the
    /// remote read it makes before pushing showed the remote default branch
    /// at exactly the commit the tracking ref already held: a fetch would
    /// have changed nothing. `default_branch_fetch_age_seconds` then counts
    /// from that read. Omitted otherwise;
    /// `AETHYME_PUSH_FETCH_SKIP_UNMOVED=off` always fetches.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub default_branch_fetch_skipped_unmoved: bool,
    /// With `--pr`: the change measured against `[review] pr_size` (#239).
    /// Error mode refuses an oversized change before publishing it. Omitted
    /// without `--pr`, or when a warning/off-mode change could not be measured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_size: Option<crate::PrSizeReport>,
    /// With `--pr` and `[review.boundaries]`: the change measured against the
    /// boundaries. Error mode refuses an unexempted crossing before
    /// publishing it. Omitted without `--pr`, without the table, or when a
    /// warning-mode change could not be measured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub boundary: Option<crate::BoundaryFinding>,
    /// With `--pr` and `[review.boundaries] forbid_imports`: the imports the
    /// change adds across a forbidden direction. Error mode refuses a new,
    /// unexempted one before publishing; a graph that could not answer is
    /// `unavailable` and never refuses. Omitted without `--pr`, or without
    /// `forbid_imports`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub boundary_imports: Option<crate::ImportBoundaryFinding>,
    /// `[review.file_rules]` measured on the pushed change: code files over
    /// the function or line limit. A blocking finding refuses the push before
    /// anything is pushed, so a report here holds warnings at most; an
    /// unmeasurable change is `measured: false` with a notice. Omitted when
    /// both rules are off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_rules: Option<crate::FileRuleReport>,
    /// With `[review] run_on_push`: what the review run for `pr` did, or why
    /// it did not run or failed. The push itself succeeded either way.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_run: Option<serde_json::Value>,
    /// `[proof] run_on_push`: `{"status": "spawned"}`, `"disabled"`, or
    /// `"skipped"` with a `reason`. The run is detached; the push never waits
    /// for it and never fails because of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proof_run: Option<serde_json::Value>,
    /// What freshening did before the push (see `session_freshen`): whether the
    /// branch was stale, what caught it up, or why that was skipped.
    pub freshened: Option<crate::FreshenReport>,
    /// Internal phase timings for command telemetry.
    #[serde(skip)]
    pub phase_timings_ms: std::collections::BTreeMap<String, u64>,
    /// `owner/name` the push targeted; the review run on push needs it.
    #[serde(skip)]
    pub repository: String,
}

/// What `broker push --plan` would do. Nothing is pushed; the remote branch
/// is read once, the same read the push makes under its lock.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SessionPushPlan {
    pub session_id: i64,
    pub branch: String,
    /// Empty when no trusted default branch names a remote.
    pub remote: String,
    pub destination_ref: String,
    /// The session branch head a push would send; `None` when the branch is
    /// missing.
    pub proposed_sha: Option<String>,
    /// The remote branch as this broker last knew it: the newer of the oid
    /// the last `broker push` recorded and the remote-tracking ref.
    pub remote_sha_last_known: Option<String>,
    /// The oid the last `broker push` of this session recorded.
    pub remote_sha_recorded: Option<String>,
    /// The remote-tracking ref for the branch.
    pub remote_sha_tracking: Option<String>,
    /// The remote branch as read now (`None`: no branch there). Only
    /// meaningful when `remote_observed` is true.
    pub remote_sha_observed: Option<String>,
    pub remote_observed: bool,
    /// Why the remote could not be read, when it could not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_read_error: Option<String>,
    /// `fast_forward`, `lease`, `up_to_date` or `would_refuse`.
    pub mode: &'static str,
    /// The oid a lease would expect the remote branch to hold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lease_expected_sha: Option<String>,
    /// Why a push would refuse.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
    /// Commits no remote-tracking ref holds yet.
    pub commits_to_push: Option<u32>,
    /// Always false: a plan never pushes.
    pub pushed: bool,
    /// The command that performs this push.
    pub command: String,
}

/// How many paths `broker push` left behind, and a few of them.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct UncommittedCounts {
    /// Tracked paths with staged or unstaged changes.
    pub modified: u32,
    /// Untracked entries; an untracked directory is one entry.
    pub untracked_entries: u32,
    /// Up to [`UNCOMMITTED_SAMPLE`] paths, modified first.
    pub sample: Vec<String>,
}

/// How many uncommitted paths a push report names.
pub const UNCOMMITTED_SAMPLE: usize = 5;

impl From<&crate::UncommittedSummary> for UncommittedCounts {
    fn from(summary: &crate::UncommittedSummary) -> Self {
        let count = |paths: &Vec<String>| u32::try_from(paths.len()).unwrap_or(u32::MAX);
        Self {
            modified: count(&summary.modified),
            untracked_entries: count(&summary.untracked),
            sample: summary
                .modified
                .iter()
                .chain(&summary.untracked)
                .take(UNCOMMITTED_SAMPLE)
                .cloned()
                .collect(),
        }
    }
}
