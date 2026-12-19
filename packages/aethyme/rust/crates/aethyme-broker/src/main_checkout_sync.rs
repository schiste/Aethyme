//! Keep the repository's primary checkout on its remote default branch.
//!
//! Agents and people read code in the primary checkout. On the busiest
//! repository it sat 4,716 commits behind its remote default branch for ten
//! days, because the only update attempt refused whenever the checkout had
//! any local change at all, and the broker's own leftovers under `.aethyme/`
//! counted as local changes.
//!
//! An attempt here moves the checkout only by fast-forward, only when it is on
//! the default branch with no commits of its own and no Git operation in
//! progress, and only when no path the update changes is also changed locally
//! (modified, staged, renamed, or an untracked file in the way). That overlap
//! is computed first so a refusal can name the paths, but Git stays the
//! arbiter: the index and tree move first by a two-tree `read-tree -m -u`,
//! which refuses rather than overwrite any local change, and the branch ref
//! moves last by compare-and-swap
//! ([`GitRepo::update_tree_preserving_local_changes`], then
//! [`GitRepo::swap_branch_ref`]). Each step is journaled by a marker in the
//! broker's run state ([`move_step`]); a later attempt that finds one finishes
//! or drops the move only when the tree is provably at one end
//! ([`resolve_marker`]), and otherwise holds with `main-checkout.interrupted`.
//! Large jumps advance in steps of at most [`STEP_MAX_CHANGED_PATHS`] paths.
//!
//! Attempts run from two places: before the everyday commands run in the
//! primary checkout (no fetch), and from the detached background worker on a
//! timer, which first fetches the default branch once. Every attempt records
//! its result in broker meta, which `status` turns into the
//! `main-checkout.behind` advice and the `main_checkout` field.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use crate::git::GitRepo;

/// Broker meta key holding the last recorded [`MainCheckoutStatus`].
pub(crate) const STATE_META_KEY: &str = "main_checkout.sync_state";
/// Broker meta key: epoch ms at which the timer lane is next due.
pub(crate) const DUE_META_KEY: &str = "main_checkout.sync_due_at_ms";
/// Broker meta key: set by a launcher that claimed the timer slot, cleared
/// by the worker lane that serves it.
pub(crate) const REQUEST_META_KEY: &str = "main_checkout.sync_requested";
/// The lifecycle-lock lane name of the timer attempt.
const LIFECYCLE_LANE: &str = "main_checkout_sync";
/// Status advice id.
pub(crate) const ADVICE_ID: &str = "main-checkout.behind";
/// Status advice id for an unresolved interrupted move.
pub(crate) const INTERRUPTED_ADVICE_ID: &str = "main-checkout.interrupted";
/// Blocking paths a record or advice names; the rest are counted.
pub(crate) const BLOCKING_PATH_LIMIT: usize = 10;
/// Longest wait between fetch attempts after repeated failures.
const FETCH_BACKOFF_MAX_MS: i64 = 6 * 60 * 60 * 1000;
/// Upper bound on the timer lane's one fetch.
const FETCH_BUDGET_MAX: Duration = Duration::from_secs(120);
/// `.aethyme/` entries one litter sweep inspects at most.
const LITTER_SCAN_LIMIT: usize = 512;
/// Files one maintenance-hold directory may hold to be swept.
const HOLD_FILE_LIMIT: usize = 64;
/// A staged GC lock file is stale only past this age.
const GC_LOCK_STAGING_MAX_AGE: Duration = Duration::from_secs(60 * 60);
/// A completed maintenance-hold directory is kept this long.
const MAINTENANCE_HOLD_RETENTION: Duration = Duration::from_secs(24 * 60 * 60);

/// `[main_checkout]` in `.aethyme/config.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SyncConfig {
    /// Whether attempts may move the checkout at all.
    pub(crate) auto_sync: bool,
    /// Minutes between timer attempts; 0 disables the timer.
    pub(crate) sync_interval_minutes: u64,
    /// Advice fires once the checkout is more than this many commits behind.
    pub(crate) behind_threshold_commits: u64,
    /// ...or behind at all and not synced for more than this many hours.
    pub(crate) behind_threshold_hours: u64,
    /// Let a move run clean/smudge filters (Git LFS and the like).
    pub(crate) allow_filters: bool,
    /// The checkout is stuck (advice severity `blocked`) once it has been
    /// held and behind for more than this many hours...
    pub(crate) stuck_hold_hours: u64,
    /// ...or is held and more than this many commits behind.
    pub(crate) stuck_behind_commits: u64,
    /// Owner policy: globs of tracked paths whose local modifications are
    /// regenerable output. An unstaged modification of a matching file does
    /// not hold the fast-forward; it is backed up and reset first.
    pub(crate) regenerable_outputs: Vec<String>,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            auto_sync: true,
            sync_interval_minutes: 15,
            behind_threshold_commits: 50,
            behind_threshold_hours: 24,
            allow_filters: false,
            stuck_hold_hours: 24,
            stuck_behind_commits: 500,
            regenerable_outputs: Vec::new(),
        }
    }
}

impl SyncConfig {
    fn interval_ms(&self) -> Option<i64> {
        (self.auto_sync && self.sync_interval_minutes > 0).then(|| {
            i64::try_from(self.sync_interval_minutes.saturating_mul(60_000)).unwrap_or(i64::MAX)
        })
    }

    fn threshold_ms(&self) -> i64 {
        i64::try_from(self.behind_threshold_hours.saturating_mul(3_600_000)).unwrap_or(i64::MAX)
    }

    fn stuck_hold_ms(&self) -> i64 {
        i64::try_from(self.stuck_hold_hours.saturating_mul(3_600_000)).unwrap_or(i64::MAX)
    }
}

/// Read `[main_checkout]`. A missing file or table is the default; a key of
/// the wrong type keeps that key's default and is reported.
pub(crate) fn load_config(main_root: &Path) -> (SyncConfig, Option<String>) {
    let text = match aethyme_config::read_config_toml(
        &main_root.join(aethyme_config::CONFIG_DIR),
        "config",
    ) {
        Ok(Some((_, text))) => text,
        Ok(None) => return (SyncConfig::default(), None),
        Err(error) => return (SyncConfig::default(), Some(error.to_string())),
    };
    match toml::from_str::<toml::Value>(&text) {
        Ok(root) => parse_config(root.get("main_checkout")),
        Err(error) => (
            SyncConfig::default(),
            Some(format!("cannot parse .aethyme/config.toml: {error}")),
        ),
    }
}

fn parse_config(table: Option<&toml::Value>) -> (SyncConfig, Option<String>) {
    let mut config = SyncConfig::default();
    let Some(table) = table else {
        return (config, None);
    };
    let mut problems = Vec::new();
    let Some(table) = table.as_table() else {
        return (config, Some("[main_checkout] is not a table".into()));
    };
    if let Some(value) = table.get("auto_sync") {
        match value.as_bool() {
            Some(flag) => config.auto_sync = flag,
            None => problems.push("auto_sync must be true or false"),
        }
    }
    if let Some(value) = table.get("allow_filters") {
        match value.as_bool() {
            Some(flag) => config.allow_filters = flag,
            None => problems.push("allow_filters must be true or false"),
        }
    }
    if let Some(value) = table.get("regenerable_outputs") {
        match value.as_array().map(|items| {
            items
                .iter()
                .map(|item| item.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>()
        }) {
            Some(Some(globs)) => config.regenerable_outputs = globs,
            _ => problems.push("regenerable_outputs must be an array of strings"),
        }
    }
    let mut integer = |key: &str, minimum: u64, slot: &mut u64, problem: &'static str| {
        if let Some(value) = table.get(key) {
            match value.as_integer().and_then(|n| u64::try_from(n).ok()) {
                Some(n) if n >= minimum => *slot = n,
                _ => problems.push(problem),
            }
        }
    };
    integer(
        "sync_interval_minutes",
        0,
        &mut config.sync_interval_minutes,
        "sync_interval_minutes must be a non-negative integer",
    );
    integer(
        "behind_threshold_commits",
        1,
        &mut config.behind_threshold_commits,
        "behind_threshold_commits must be a positive integer",
    );
    integer(
        "behind_threshold_hours",
        1,
        &mut config.behind_threshold_hours,
        "behind_threshold_hours must be a positive integer",
    );
    integer(
        "stuck_hold_hours",
        1,
        &mut config.stuck_hold_hours,
        "stuck_hold_hours must be a positive integer",
    );
    integer(
        "stuck_behind_commits",
        1,
        &mut config.stuck_behind_commits,
        "stuck_behind_commits must be a positive integer",
    );
    let problem =
        (!problems.is_empty()).then(|| format!("[main_checkout]: {}", problems.join("; ")));
    (config, problem)
}

/// Why an attempt left the checkout where it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncReason {
    /// A path the update changes is also changed locally, or an untracked
    /// file is in its way.
    LocalChangesOverlap,
    /// The checkout is on a branch other than the default branch.
    NotOnDefaultBranch,
    /// HEAD is detached.
    Detached,
    /// The checkout has commits its upstream does not contain.
    LocalCommits,
    /// A merge, rebase, cherry-pick, revert or bisect is in progress, or
    /// another Git process holds the index lock.
    OperationInProgress,
    /// Sparse checkout, assume-unchanged or skip-worktree entries hide local
    /// state from the overlap check.
    HiddenLocalState,
    /// A live broker session works in the primary checkout.
    LiveSession,
    /// Git refused the update (the arbiter caught what the preflight missed).
    GitRefused,
    /// HEAD or the upstream moved during the preflight.
    ChangedDuringPreflight,
    /// The checkout could not be inspected.
    InspectionFailed,
    /// Fetching the default branch failed.
    FetchFailed,
    /// `[main_checkout] auto_sync = false`.
    Disabled,
    /// A move was interrupted and could not be proven finished or rolled
    /// back (`main-checkout.interrupted`).
    Interrupted,
    /// Clean/smudge filters apply to paths the update changes.
    FiltersConfigured,
    /// `status` found unrelated local changes; it moves only a clean
    /// checkout and leaves the rest to the background sync.
    DeferredToBackground,
}

impl SyncReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LocalChangesOverlap => "local_changes_overlap",
            Self::NotOnDefaultBranch => "not_on_default_branch",
            Self::Detached => "detached",
            Self::LocalCommits => "local_commits",
            Self::OperationInProgress => "operation_in_progress",
            Self::HiddenLocalState => "hidden_local_state",
            Self::LiveSession => "live_session",
            Self::GitRefused => "git_refused",
            Self::ChangedDuringPreflight => "changed_during_preflight",
            Self::InspectionFailed => "inspection_failed",
            Self::FetchFailed => "fetch_failed",
            Self::Disabled => "disabled",
            Self::Interrupted => "interrupted",
            Self::FiltersConfigured => "filters_configured",
            Self::DeferredToBackground => "deferred_to_background",
        }
    }

    /// The phase counter recording one held attempt for this reason.
    fn counter(self) -> &'static str {
        match self {
            Self::LocalChangesOverlap => "main_checkout_sync_held_local_changes_overlap",
            Self::NotOnDefaultBranch => "main_checkout_sync_held_not_on_default_branch",
            Self::Detached => "main_checkout_sync_held_detached",
            Self::LocalCommits => "main_checkout_sync_held_local_commits",
            Self::OperationInProgress => "main_checkout_sync_held_operation_in_progress",
            Self::HiddenLocalState => "main_checkout_sync_held_hidden_local_state",
            Self::LiveSession => "main_checkout_sync_held_live_session",
            Self::GitRefused => "main_checkout_sync_held_git_refused",
            Self::ChangedDuringPreflight => "main_checkout_sync_held_changed_during_preflight",
            Self::InspectionFailed => "main_checkout_sync_held_inspection_failed",
            Self::FetchFailed => "main_checkout_sync_held_fetch_failed",
            Self::Disabled => "main_checkout_sync_held_disabled",
            Self::Interrupted => "main_checkout_sync_held_interrupted",
            Self::FiltersConfigured => "main_checkout_sync_held_filters_configured",
            Self::DeferredToBackground => "main_checkout_sync_held_deferred_to_background",
        }
    }
}

/// One refusal: why, a sentence for people, the command that shows more, and
/// the paths in the way (overlaps only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hold {
    pub(crate) reason: SyncReason,
    pub(crate) message: String,
    pub(crate) command: String,
    pub(crate) paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SyncOutcome {
    /// Already at its upstream.
    Current,
    /// Fast-forwarded, to the upstream or (bounded steps) part of the way.
    Advanced {
        from: String,
        to: String,
        commits: u64,
        /// Why it stopped short of the upstream, when it did for a reason.
        remaining: Option<Hold>,
    },
    /// Left where it was.
    Held(Hold),
    /// No upstream: nothing to follow, nothing to report.
    NoUpstream,
}

/// What an attempt saw, whatever its outcome.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Observed {
    pub(crate) branch: Option<String>,
    pub(crate) upstream_ref: Option<String>,
    pub(crate) head: Option<String>,
    pub(crate) upstream_head: Option<String>,
    pub(crate) behind: Option<u64>,
    pub(crate) ahead: Option<u64>,
    /// Local changes outside the broker's own files.
    pub(crate) local_changes: Option<u64>,
    /// Local entries recognised as the broker's own state and ignored.
    pub(crate) broker_paths_ignored: Option<u64>,
    /// The adopted session that held the move, when one did.
    pub(crate) blocking_session_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Attempt {
    pub(crate) outcome: SyncOutcome,
    pub(crate) observed: Observed,
    pub(crate) overlap_check: Option<Duration>,
    pub(crate) fast_forward: Option<Duration>,
}

/// The broker's own state and leftovers under `.aethyme/`: never a local
/// change of the person or agent using the checkout. The declared runtime
/// paths (database, logs, locks, run state, worktrees, reviews, GC journal),
/// the GC journal archive directory, staged GC lock files and maintenance
/// hold directories. Not `config.toml`, `overrides/` or any other file a
/// person edits.
pub(crate) fn is_broker_owned_path(path: &str) -> bool {
    if crate::runtime_paths::is_broker_runtime_path(path) {
        return true;
    }
    let Some(rest) = path.strip_prefix(".aethyme/") else {
        return false;
    };
    let first = rest.split('/').next().unwrap_or(rest);
    first == "gc-journal-archives"
        || parse_gc_lock_staging_name(first).is_some()
        || (is_maintenance_hold_name(first) && rest.len() > first.len())
}

/// `(pid, created_at_nanos)` of a `.gc.lock.<pid>.<nanos>` staging name.
fn parse_gc_lock_staging_name(name: &str) -> Option<(u32, u128)> {
    let (pid, nanos) = name.strip_prefix(".gc.lock.")?.split_once('.')?;
    if pid.is_empty() || nanos.is_empty() {
        return None;
    }
    if !pid.bytes().all(|b| b.is_ascii_digit()) || !nanos.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((pid.parse().ok()?, nanos.parse().ok()?))
}

fn is_maintenance_hold_name(name: &str) -> bool {
    name.strip_prefix(".operator-")
        .and_then(|rest| rest.split_once("-maintenance-hold-"))
        .is_some_and(|(release, suffix)| !release.is_empty() && !suffix.is_empty())
}

/// How one attempt may act.
#[derive(Debug, Clone)]
pub(crate) struct AttemptOptions {
    /// Off (`auto_sync = false`): measure and record only.
    pub(crate) allow_move: bool,
    /// Move a checkout with unrelated local changes. Off for `status`, which
    /// moves only a clean checkout, as it did before.
    pub(crate) allow_dirty: bool,
    /// `[main_checkout] allow_filters`.
    pub(crate) allow_filters: bool,
    /// Fast-forward steps this attempt may take.
    pub(crate) max_steps: usize,
    /// No further step starts after this.
    pub(crate) deadline: Option<Instant>,
    /// Changed paths one step may update.
    pub(crate) step_max_paths: usize,
    /// `[main_checkout] regenerable_outputs`.
    pub(crate) regenerable_outputs: Vec<String>,
}

impl AttemptOptions {
    /// Before a command: one bounded step, no fetch.
    pub(crate) fn foreground(config: &SyncConfig, allow_dirty: bool) -> Self {
        Self {
            allow_move: config.auto_sync,
            allow_dirty,
            allow_filters: config.allow_filters,
            max_steps: 1,
            deadline: None,
            step_max_paths: STEP_MAX_CHANGED_PATHS,
            regenerable_outputs: config.regenerable_outputs.clone(),
        }
    }

    /// The background worker: bounded steps until a time budget runs out.
    pub(crate) fn worker(config: &SyncConfig) -> Self {
        Self {
            allow_move: config.auto_sync,
            allow_dirty: true,
            allow_filters: config.allow_filters,
            max_steps: WORKER_MAX_STEPS,
            deadline: Some(Instant::now() + WORKER_STEP_BUDGET),
            step_max_paths: STEP_MAX_CHANGED_PATHS,
            regenerable_outputs: config.regenerable_outputs.clone(),
        }
    }
}

/// Attempt to fast-forward the primary checkout at `main_root`. Never
/// fetches.
pub(crate) fn attempt(checkout: &GitRepo, main_root: &Path, options: AttemptOptions) -> Attempt {
    attempt_with(checkout, main_root, options, &mut || true)
}

/// [`attempt`] with the test hook [`move_step`] runs between its tree and
/// ref updates.
pub(crate) fn attempt_with(
    checkout: &GitRepo,
    main_root: &Path,
    options: AttemptOptions,
    between: &mut dyn FnMut() -> bool,
) -> Attempt {
    let mut observed = Observed::default();
    let root_text = main_root.to_string_lossy().into_owned();
    let quoted_root = crate::broker::shell_quote(&root_text);
    let status_command = format!("git -C {quoted_root} status --short --branch");
    let held = |observed: Observed, reason, message: &str, command: &str| Attempt {
        outcome: SyncOutcome::Held(Hold {
            reason,
            message: message.to_string(),
            command: command.to_string(),
            paths: Vec::new(),
        }),
        observed,
        overlap_check: None,
        fast_forward: None,
    };

    let Ok(branch) = checkout.current_branch() else {
        return held(
            observed,
            SyncReason::InspectionFailed,
            "could not determine the current branch",
            &status_command,
        );
    };
    if branch == "HEAD" {
        return held(
            observed,
            SyncReason::Detached,
            "the checkout is detached",
            &status_command,
        );
    }
    observed.branch = Some(branch.clone());
    match checkout.in_progress_operation() {
        Ok(None) => {}
        Ok(Some(operation)) => {
            return held(
                observed,
                SyncReason::OperationInProgress,
                operation,
                &status_command,
            );
        }
        Err(_) => {
            return held(
                observed,
                SyncReason::InspectionFailed,
                "could not verify that no Git operation is in progress",
                &status_command,
            );
        }
    }
    // A session adopted on the primary checkout means an agent works in it:
    // moving HEAD under that agent is never this attempt's decision.
    match adopted_session_hold(main_root) {
        Ok(None) => {}
        Ok(Some(in_use)) => {
            let session = in_use.session_id;
            let age = human_age(crate::clock::epoch_ms() - in_use.last_activity_at);
            observed.blocking_session_id = Some(session);
            return held(
                observed,
                SyncReason::LiveSession,
                &format!(
                    "live broker session {session} works in this checkout ({}; last activity {age} ago)",
                    in_use.why
                ),
                &format!("aethyme broker status --session {session}"),
            );
        }
        Err(()) => {
            return held(
                observed,
                SyncReason::InspectionFailed,
                "could not verify that no live broker session works in this checkout",
                "aethyme broker status",
            );
        }
    }
    // An interrupted move is resolved before anything else: never report
    // Current and never start a move while one is unresolved.
    match read_marker(main_root) {
        Ok(None) => {}
        Ok(Some(marker)) => match resolve_marker(checkout, main_root, &marker) {
            Recovery::Cleared(kind) => {
                crate::phase_telemetry::add(
                    if kind == "finished" {
                        "main_checkout_marker_finished"
                    } else {
                        "main_checkout_marker_rolled_back"
                    },
                    Duration::ZERO,
                );
            }
            Recovery::Hold(reason, message) => {
                crate::phase_telemetry::add("main_checkout_marker_unresolved", Duration::ZERO);
                let command = interrupted_commands(main_root, Some(&marker)).remove(0);
                return held(observed, reason, &message, &command);
            }
        },
        Err(error) => {
            let command = interrupted_commands(main_root, None).remove(2);
            return held(observed, SyncReason::Interrupted, &error, &command);
        }
    }
    let Some((upstream_ref, upstream_commit)) = checkout.tracking_upstream() else {
        return Attempt {
            outcome: SyncOutcome::NoUpstream,
            observed,
            overlap_check: None,
            fast_forward: None,
        };
    };
    observed.upstream_ref = Some(upstream_ref.clone());
    observed.upstream_head = Some(upstream_commit.clone());
    let default_ref = checkout
        .upstream_default()
        .map_or_else(|| upstream_ref.clone(), |(reference, _)| reference);
    let default_branch = default_ref
        .split_once('/')
        .map_or(default_ref.as_str(), |(_, branch)| branch)
        .to_string();
    if default_ref != upstream_ref || branch != default_branch {
        return held(
            observed,
            SyncReason::NotOnDefaultBranch,
            &format!(
                "the checkout is on {branch} (tracking {upstream_ref}), not on the default branch {default_ref}"
            ),
            &format!(
                "git -C {quoted_root} switch {}",
                crate::broker::shell_quote(&default_branch)
            ),
        );
    }
    let Ok(head) = checkout.head_commit() else {
        return held(
            observed,
            SyncReason::InspectionFailed,
            "could not determine the checkout HEAD",
            &status_command,
        );
    };
    observed.head = Some(head.clone());
    if head == upstream_commit {
        observed.behind = Some(0);
        observed.ahead = Some(0);
        return Attempt {
            outcome: SyncOutcome::Current,
            observed,
            overlap_check: None,
            fast_forward: None,
        };
    }
    observed.behind = checkout.commit_count_between(&head, &upstream_commit).ok();
    observed.ahead = checkout.commit_count_between(&upstream_commit, &head).ok();
    if checkout.is_ancestor(&upstream_commit, &head) {
        let range = format!("{upstream_ref}..HEAD");
        return held(
            observed,
            SyncReason::LocalCommits,
            "the checkout has commits that its upstream does not contain",
            &format!(
                "git -C {quoted_root} log --oneline --decorate {}",
                crate::broker::shell_quote(&range)
            ),
        );
    }
    if !checkout.is_ancestor(&head, &upstream_commit) {
        let range = format!("HEAD...{upstream_ref}");
        return held(
            observed,
            SyncReason::LocalCommits,
            "the checkout and its upstream have diverged",
            &format!(
                "git -C {quoted_root} log --oneline --decorate --left-right {}",
                crate::broker::shell_quote(&range)
            ),
        );
    }
    let merge_command = format!(
        "git -C {quoted_root} merge --ff-only {}",
        crate::broker::shell_quote(&upstream_ref)
    );
    if !options.allow_move {
        return held(
            observed,
            SyncReason::Disabled,
            "automatic main-checkout sync is off ([main_checkout] auto_sync = false)",
            &merge_command,
        );
    }
    match (
        checkout.config_get("core.sparseCheckout").as_deref(),
        checkout.has_hidden_index_entries(),
    ) {
        (Some("true"), _) | (_, Ok(true)) => {
            return held(
                observed,
                SyncReason::HiddenLocalState,
                "sparse checkout, assume-unchanged or skip-worktree entries hide local state",
                &format!("git -C {quoted_root} ls-files -v"),
            );
        }
        (_, Err(_)) => {
            return held(
                observed,
                SyncReason::InspectionFailed,
                "could not list index entry flags",
                &status_command,
            );
        }
        _ => {}
    }
    // Local changes, read once: nothing in this attempt changes them.
    let Ok(local) = local_changes(checkout) else {
        return held(
            observed,
            SyncReason::InspectionFailed,
            "could not list the local changes",
            &status_command,
        );
    };
    observed.local_changes = Some(local.count);
    observed.broker_paths_ignored = Some(local.broker_paths_ignored);

    let mut current = head.clone();
    let mut steps = 0usize;
    let mut overlap_total = Duration::ZERO;
    let mut forward_total = Duration::ZERO;
    let mut stop: Option<Hold> = None;
    let stop_with = |reason, message: String, command: &str, paths: Vec<String>| {
        Some(Hold {
            reason,
            message,
            command: command.to_string(),
            paths,
        })
    };
    while current != upstream_commit
        && steps < options.max_steps
        && options
            .deadline
            .is_none_or(|deadline| Instant::now() < deadline)
    {
        let planned_at = Instant::now();
        let plan = {
            let _span = crate::phase_telemetry::span("main_checkout_overlap_check");
            plan_step(checkout, &current, &upstream_commit, options.step_max_paths)
        };
        let Ok((target, changes)) = plan else {
            overlap_total += planned_at.elapsed();
            stop = stop_with(
                SyncReason::InspectionFailed,
                "could not list the update's paths".into(),
                &status_command,
                Vec::new(),
            );
            break;
        };
        let paths = changes
            .iter()
            .map(|(_, path)| path.clone())
            .collect::<Vec<_>>();
        // Tracked local changes the update would touch may still be
        // Aethyme's own generated output, provably reproducible; untracked
        // and ignored files in the way always hold.
        let tracked_overlap = overlapping_paths(&paths, &local.tracked, &[]);
        let mut blocking = overlapping_paths(&paths, &[], &local.untracked)
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>();
        blocking.extend(ignored_collisions(main_root, &changes));
        let generated = judge_generated(
            checkout,
            main_root,
            &target,
            &tracked_overlap,
            &options.regenerable_outputs,
        );
        blocking.extend(generated.held.iter().map(|(path, _)| path.clone()));
        overlap_total += planned_at.elapsed();
        if !blocking.is_empty() {
            let blocking = blocking.into_iter().collect::<Vec<_>>();
            let mut message = overlap_message(&blocking);
            if !generated.held.is_empty() {
                message.push_str(&generated_hold_advice(&quoted_root, &generated.held));
            }
            stop = stop_with(
                SyncReason::LocalChangesOverlap,
                message,
                &status_command,
                blocking,
            );
            break;
        }
        if !options.allow_filters {
            match filters_apply(checkout, &paths) {
                Ok(false) => {}
                Ok(true) => {
                    stop = stop_with(
                        SyncReason::FiltersConfigured,
                        "clean/smudge filters (for example Git LFS) apply to paths the update changes, and they can run programs or reach the network; set [main_checkout] allow_filters = true to allow them".into(),
                        &merge_command,
                        Vec::new(),
                    );
                    break;
                }
                Err(_) => {
                    stop = stop_with(
                        SyncReason::InspectionFailed,
                        "could not check which filters apply to the update".into(),
                        &status_command,
                        Vec::new(),
                    );
                    break;
                }
            }
        }
        if !options.allow_dirty && local.count > 0 {
            stop = stop_with(
                SyncReason::DeferredToBackground,
                format!(
                    "{} local change(s): `status` moves only a clean checkout; the background sync or a mutating command will",
                    local.count
                ),
                &status_command,
                Vec::new(),
            );
            break;
        }
        let still_same = checkout.current_branch().ok().as_deref() == Some(branch.as_str())
            && checkout.head_commit().ok().as_deref() == Some(current.as_str())
            && checkout
                .tracking_upstream()
                .is_some_and(|(current_ref, current_commit)| {
                    current_ref == upstream_ref && current_commit == upstream_commit
                });
        if !still_same {
            stop = stop_with(
                SyncReason::ChangedDuringPreflight,
                "the checkout changed during fast-forward preflight".into(),
                &status_command,
                Vec::new(),
            );
            break;
        }
        let forward_started = Instant::now();
        let result = {
            let _span = crate::phase_telemetry::span("main_checkout_fast_forward");
            move_step_replacing(
                checkout,
                main_root,
                &branch,
                &current,
                &target,
                &generated.replace,
                between,
            )
        };
        forward_total += forward_started.elapsed();
        match result {
            StepResult::Moved => {
                crate::phase_telemetry::add("main_checkout_step", Duration::ZERO);
                current = target;
                steps += 1;
            }
            StepResult::Refused(message) => {
                stop = stop_with(
                    SyncReason::GitRefused,
                    format!(
                        "Git refused to fast-forward without touching local changes: {message}"
                    ),
                    &merge_command,
                    Vec::new(),
                );
                break;
            }
            StepResult::Interrupted => {
                stop = stop_with(
                    SyncReason::Interrupted,
                    "the move stopped between its tree update and its ref update".into(),
                    &interrupted_commands(main_root, None)[0],
                    Vec::new(),
                );
                break;
            }
            StepResult::Unresolved(message) => {
                stop = stop_with(
                    SyncReason::Interrupted,
                    message,
                    &interrupted_commands(main_root, None)[0],
                    Vec::new(),
                );
                break;
            }
        }
    }
    let overlap_check = Some(overlap_total);
    let fast_forward = (steps > 0 || forward_total > Duration::ZERO).then_some(forward_total);
    observed.head = Some(current.clone());
    observed.behind = checkout
        .commit_count_between(&current, &upstream_commit)
        .ok();
    observed.ahead = Some(0);
    if steps > 0 {
        let commits = checkout.commit_count_between(&head, &current).unwrap_or(0);
        return Attempt {
            outcome: SyncOutcome::Advanced {
                from: head,
                to: current,
                commits,
                remaining: stop,
            },
            observed,
            overlap_check,
            fast_forward,
        };
    }
    let hold = stop.unwrap_or_else(|| Hold {
        reason: SyncReason::InspectionFailed,
        message: "no step fitted in this attempt's budget".into(),
        command: status_command,
        paths: Vec::new(),
    });
    Attempt {
        outcome: SyncOutcome::Held(hold),
        observed,
        overlap_check,
        fast_forward,
    }
}

/// A locally changed file the update touches whose bytes are proven to be
/// Aethyme's own generated output (or already the update's content), so it
/// may be put back to its committed content before the move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Replacement {
    pub(crate) path: String,
    /// The blob the working file had when it was proven.
    pub(crate) blob: String,
    /// `matches_target`, `unedited_generated_policy`, `current_template`,
    /// `recorded_in_history` or `declared_regenerable` (the owner's
    /// `[main_checkout] regenerable_outputs`).
    pub(crate) proof: &'static str,
}

/// The tracked overlaps of one step, sorted into proven-replaceable files and
/// files that hold the move (with why).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct GeneratedJudgement {
    pub(crate) replace: Vec<Replacement>,
    pub(crate) held: Vec<(String, &'static str)>,
}

/// The owner policy file the deploy also writes. It is replaced only when
/// its bytes are already exactly the update's (`matches_target`), never by
/// template, receipt or history.
const OWNER_POLICY_PATH: &str = ".aethyme/config.toml";
/// Commits per path searched for a recorded copy of the working bytes.
const RECORDED_HISTORY_DEPTH: usize = 200;

/// Sort `overlaps` (tracked paths changed both locally and by the move to
/// `to`). A path is replaceable only when its working bytes are proven, never
/// by its path alone:
///
/// - `matches_target`: the bytes are already what the update brings;
/// - `unedited_generated_policy`: `AGENTS.md`/`CLAUDE.md` whose generated
///   receipt still hashes its whole body;
/// - `current_template`: a static deploy target byte-equal to this binary's
///   render;
/// - `recorded_in_history`: a generated file whose exact bytes were committed
///   at that path in the default branch's history, so replacing them loses
///   nothing.
///
/// - `declared_regenerable`: an unstaged modification of a tracked file the
///   owner declared in `[main_checkout] regenerable_outputs` (owner policy:
///   the declaration is the proof, since only the repository knows which
///   files its tooling rewrites). Never under `.aethyme/`.
///
/// `.aethyme/config.toml` qualifies only by `matches_target`.
///
/// Anything else holds: a non-generated path (`not_generated`), a staged
/// change (`staged`), a deleted or unreadable file (`unreadable`), edited
/// generated output (`edited`), or owner edits to the policy file
/// (`owner_edits`).
pub(crate) fn judge_generated(
    checkout: &GitRepo,
    main_root: &Path,
    to: &str,
    overlaps: &[String],
    regenerable: &[String],
) -> GeneratedJudgement {
    let mut judgement = GeneratedJudgement::default();
    if overlaps.is_empty() {
        return judgement;
    }
    let staged = checkout.index_paths_differing_from("HEAD").ok();
    for path in overlaps {
        let reason = judge_one(checkout, main_root, to, path, staged.as_ref(), regenerable);
        match reason {
            Ok(replacement) => {
                crate::phase_telemetry::add("main_checkout_generated_recognized", Duration::ZERO);
                if replacement.proof == "declared_regenerable" {
                    crate::phase_telemetry::add(
                        "main_checkout_regenerable_recognized",
                        Duration::ZERO,
                    );
                }
                judgement.replace.push(replacement);
            }
            Err(why) => {
                crate::phase_telemetry::add(
                    match why {
                        "not_generated" => "main_checkout_overlap_not_generated",
                        "staged" => "main_checkout_generated_held_staged",
                        "edited" => "main_checkout_generated_held_edited",
                        "owner_edits" => "main_checkout_generated_held_owner_edits",
                        _ => "main_checkout_generated_held_unreadable",
                    },
                    Duration::ZERO,
                );
                judgement.held.push((path.clone(), why));
            }
        }
    }
    judgement
}

fn judge_one(
    checkout: &GitRepo,
    main_root: &Path,
    to: &str,
    path: &str,
    staged: Option<&std::collections::BTreeSet<String>>,
    regenerable: &[String],
) -> Result<Replacement, &'static str> {
    let policy_file = path == OWNER_POLICY_PATH;
    let generated = aethyme_enhance::deploy::is_generated_artifact_path(path);
    let declared = is_declared_regenerable(regenerable, path);
    if !policy_file && !generated && !declared {
        return Err("not_generated");
    }
    match staged {
        Some(staged) if staged.contains(path) => return Err("staged"),
        None => return Err("unreadable"),
        Some(_) => {}
    }
    let metadata = main_root
        .join(path)
        .symlink_metadata()
        .map_err(|_| "unreadable")?;
    if !metadata.file_type().is_file() {
        return Err("unreadable");
    }
    let blob = checkout
        .hash_working_files(&[path.to_string()])
        .ok()
        .and_then(|ids| ids.into_iter().next())
        .ok_or("unreadable")?;
    let proven = |proof| {
        Ok(Replacement {
            path: path.to_string(),
            blob: blob.clone(),
            proof,
        })
    };
    if checkout.blob_at(to, path).as_deref() == Some(blob.as_str()) {
        return proven("matches_target");
    }
    // Owner policy is never replaced on other evidence: an owner may have
    // set it back to an older committed version on purpose.
    if policy_file {
        return Err("owner_edits");
    }
    if !generated {
        // Declared by the owner: the declaration is the proof.
        return proven("declared_regenerable");
    }
    {
        let content = std::fs::read_to_string(main_root.join(path)).map_err(|_| "unreadable")?;
        if matches!(path, "AGENTS.md" | "CLAUDE.md")
            && aethyme_enhance::agents::is_unedited_generated_policy(&content)
        {
            return proven("unedited_generated_policy");
        }
        if aethyme_enhance::deploy::generated_artifact_contents(path).contains(&content) {
            return proven("current_template");
        }
    }
    match checkout.recorded_blobs(to, path, RECORDED_HISTORY_DEPTH) {
        Ok(blobs) if blobs.contains(&blob) => proven("recorded_in_history"),
        Ok(_) if declared => proven("declared_regenerable"),
        Ok(_) => Err("edited"),
        Err(_) => Err("unreadable"),
    }
}

/// Whether the owner declared `path` regenerable. Never a path under
/// `.aethyme/`, whose files are owner policy or the broker's own state.
fn is_declared_regenerable(globs: &[String], path: &str) -> bool {
    !path.starts_with(".aethyme/")
        && globs
            .iter()
            .any(|glob| crate::review_trigger::path_matches(glob, path))
}

/// What to tell the owner when generated files still hold the move.
fn generated_hold_advice(quoted_root: &str, held: &[(String, &'static str)]) -> String {
    let named = held
        .iter()
        .filter(|(_, why)| *why != "not_generated")
        .map(|(path, why)| format!("{path} ({why})"))
        .collect::<Vec<_>>();
    if named.is_empty() {
        return String::new();
    }
    format!(
        ". Generated files that cannot be proven unedited: {}. Move any edit you want to keep into .aethyme/overrides/ (never into the generated file), commit generated output from a session worktree (`aethyme deploy --generated-only --repo <worktree>`), then discard the local copies with `git -C {quoted_root} restore -- <path>`; `.aethyme/config.toml` is owner policy: commit or restore your edits there yourself",
        named.join(", ")
    )
}

/// Backups of replaced generated files older than this are removed.
const BACKUP_RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// At most this many backup sets are kept.
const BACKUP_SETS_KEPT: usize = 20;

/// `.aethyme/run/main-checkout-replaced`, created when missing.
pub(crate) fn backup_root(main_root: &Path) -> Result<std::path::PathBuf, String> {
    crate::file_lock::repository_run_directory(main_root)
        .map(|run| run.join("main-checkout-replaced"))
        .map_err(|error| format!("could not prepare the generated-file backup: {error}"))
}

/// Remove backup sets past their age or beyond the newest
/// [`BACKUP_SETS_KEPT`]. Only directories named by an epoch-ms number are
/// considered; anything else there is left.
fn prune_backups(root: &Path, now_ms: i64) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut sets = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let stamp = entry.file_name().to_str()?.parse::<i64>().ok()?;
            Some((stamp, entry.path()))
        })
        .collect::<Vec<_>>();
    sets.sort_by_key(|set| std::cmp::Reverse(set.0));
    for (index, (stamp, path)) in sets.into_iter().enumerate() {
        let expired =
            index >= BACKUP_SETS_KEPT || now_ms.saturating_sub(stamp) > BACKUP_RETENTION_MS;
        if expired && std::fs::remove_dir_all(&path).is_ok() {
            crate::phase_telemetry::add("main_checkout_generated_backups_pruned", Duration::ZERO);
        }
    }
}

/// Back up and restore each proven file to its index (committed) content,
/// after re-checking its bytes against the proof. Returns the verified
/// backup set.
///
/// Each backup is checked against the proven blob and flushed to disk before
/// anything is replaced. One window remains: a write to a file between its
/// re-hash here and `checkout-index` replacing it would be lost from the
/// working tree (the backup holds the proven bytes, not that write). It is
/// one process start long, and the files are generator output nobody is
/// meant to edit in place.
pub(crate) fn replace_generated_files(
    checkout: &GitRepo,
    main_root: &Path,
    replace: &[Replacement],
) -> Result<std::path::PathBuf, String> {
    let paths = replace
        .iter()
        .map(|replacement| replacement.path.clone())
        .collect::<Vec<_>>();
    let current = checkout
        .hash_working_files(&paths)
        .map_err(|error| format!("could not re-read generated files: {}", first_line(&error)))?;
    if current
        .iter()
        .zip(replace)
        .any(|(blob, replacement)| *blob != replacement.blob)
    {
        return Err("a generated file changed after it was proven; nothing was replaced".into());
    }
    let root = backup_root(main_root)?;
    let now = crate::clock::epoch_ms();
    prune_backups(&root, now);
    let backup = root.join(now.to_string());
    for replacement in replace {
        let target = backup.join(&replacement.path);
        let copied = target
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::copy(main_root.join(&replacement.path), &target).map(|_| ()))
            .and_then(|()| std::fs::File::open(&target)?.sync_all());
        if let Err(error) = copied {
            return Err(format!(
                "could not back up {}: {error}; nothing was replaced",
                replacement.path
            ));
        }
        match checkout.hash_file_as(&replacement.path, &target) {
            Ok(blob) if blob == replacement.blob => {}
            _ => {
                return Err(format!(
                    "the backup of {} does not match its proven content; nothing was replaced",
                    replacement.path
                ));
            }
        }
    }
    if let Some(directory) = backup.parent()
        && let Ok(handle) = std::fs::File::open(directory)
    {
        handle.sync_all().ok();
    }
    checkout
        .restore_working_files_from_index(&paths)
        .map_err(|error| {
            format!(
                "could not restore generated files (backup in {}): {}",
                backup.display(),
                first_line(&error)
            )
        })?;
    add_count("main_checkout_generated_replaced", paths.len() as u64);
    Ok(backup)
}

/// Put replaced generated files back from their verified backup, for a step
/// that did not move after all. A file is put back only while it still holds
/// its committed content at `from` (what the replacement wrote); one changed
/// since is left alone and reported. Returns a note for the step's message.
pub(crate) fn restore_generated_files(
    checkout: &GitRepo,
    main_root: &Path,
    from: &str,
    replace: &[Replacement],
    backup: &Path,
) -> String {
    let paths = replace
        .iter()
        .map(|replacement| replacement.path.clone())
        .collect::<Vec<_>>();
    let current = checkout.hash_working_files(&paths).unwrap_or_default();
    let mut left = Vec::new();
    for (index, replacement) in replace.iter().enumerate() {
        let untouched = current.get(index).map(String::as_str)
            == checkout.blob_at(from, &replacement.path).as_deref();
        let restored = untouched
            && std::fs::copy(
                backup.join(&replacement.path),
                main_root.join(&replacement.path),
            )
            .is_ok();
        if restored {
            crate::phase_telemetry::add("main_checkout_generated_restored", Duration::ZERO);
        } else {
            left.push(replacement.path.clone());
        }
    }
    if left.is_empty() {
        format!(
            "; the replaced generated files were put back from {}",
            backup.display()
        )
    } else {
        format!(
            "; these replaced generated files were not put back (they changed meanwhile): {}; their backups are in {}",
            left.join(", "),
            backup.display()
        )
    }
}

fn overlap_message(blocking: &[String]) -> String {
    let total = blocking.len();
    let named = blocking
        .iter()
        .take(BLOCKING_PATH_LIMIT)
        .cloned()
        .collect::<Vec<_>>();
    let more = total.saturating_sub(named.len());
    format!(
        "{total} locally changed path(s) would be changed by the update: {}{}",
        named.join(", "),
        if more > 0 {
            format!(" (and {more} more)")
        } else {
            String::new()
        }
    )
}

/// The primary checkout's local changes, read once per attempt.
struct LocalChanges {
    tracked: Vec<String>,
    untracked: Vec<String>,
    /// Outside the broker's own files.
    count: u64,
    broker_paths_ignored: u64,
}

fn local_changes(checkout: &GitRepo) -> Result<LocalChanges, ()> {
    let tracked = checkout.locally_changed_tracked_paths().map_err(|_| ())?;
    let untracked = checkout.untracked_paths_readonly().map_err(|_| ())?;
    let broker_paths_ignored = tracked
        .iter()
        .chain(untracked.iter())
        .filter(|path| is_broker_owned_path(path))
        .count() as u64;
    let count = (tracked.len() + untracked.len()) as u64 - broker_paths_ignored;
    Ok(LocalChanges {
        tracked,
        untracked,
        count,
        broker_paths_ignored,
    })
}

/// The next fast-forward target from `from` toward `to` whose change set
/// has at most `max_paths` paths (at least one commit), and that change set.
/// A jump that fits moves in one step; a larger one advances along `to`'s
/// first-parent line, so each step's tree update stays bounded and is
/// journaled on its own.
fn plan_step(
    checkout: &GitRepo,
    from: &str,
    to: &str,
    max_paths: usize,
) -> Result<(String, Vec<(u8, String)>), ()> {
    let changed = |target: &str| {
        checkout
            .changed_between_with_status(from, target)
            .map_err(|_| ())
    };
    let whole = changed(to)?;
    if whole.len() <= max_paths {
        return Ok((to.to_string(), whole));
    }
    let chain = checkout.fast_forward_steps(from, to).map_err(|_| ())?;
    let Some(first) = chain.first() else {
        return Ok((to.to_string(), whole));
    };
    let mut best = 0usize;
    let mut best_changes = changed(first)?;
    if best_changes.len() > max_paths {
        return Ok((first.clone(), best_changes));
    }
    let (mut low, mut high) = (1usize, chain.len().saturating_sub(1));
    while low <= high {
        let middle = low + (high - low) / 2;
        let candidate = changed(&chain[middle])?;
        if candidate.len() <= max_paths {
            best = middle;
            best_changes = candidate;
            low = middle + 1;
        } else {
            high = middle - 1;
        }
    }
    Ok((chain[best].clone(), best_changes))
}

/// Paths the update adds where something already exists on disk, or whose
/// parent directory exists as a file that the update does not remove. This
/// catches ignored files, which `ls-files --others --exclude-standard` does
/// not list. `lstat` answers case-insensitively where the filesystem is.
fn ignored_collisions(main_root: &Path, changes: &[(u8, String)]) -> Vec<String> {
    let removed = changes
        .iter()
        .filter(|(status, _)| matches!(status, b'D' | b'T'))
        .map(|(_, path)| path.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    let mut collisions = Vec::new();
    for (status, path) in changes {
        if *status != b'A' {
            continue;
        }
        if main_root.join(path).symlink_metadata().is_ok() {
            collisions.push(path.clone());
        }
        for parent in ancestors(path) {
            if !removed.contains(parent)
                && main_root
                    .join(parent)
                    .symlink_metadata()
                    .is_ok_and(|metadata| !metadata.is_dir())
            {
                collisions.push(parent.to_string());
            }
        }
    }
    collisions
}

/// Whether a clean/smudge filter driver is configured and applies to one of
/// `paths` (or the update changes a `.gitattributes` file).
fn filters_apply(checkout: &GitRepo, paths: &[String]) -> Result<bool, crate::GitError> {
    if !checkout.filter_drivers_configured()? {
        return Ok(false);
    }
    if paths
        .iter()
        .any(|path| path == ".gitattributes" || path.ends_with("/.gitattributes"))
    {
        return Ok(true);
    }
    Ok(!checkout.paths_with_filter_attribute(paths)?.is_empty())
}

/// The journal of one in-flight move, written before the tree update and
/// removed after the ref update. Its presence on a later attempt means the
/// move was interrupted.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct MoveMarker {
    pub(crate) schema_version: u32,
    pub(crate) branch: String,
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) started_at: i64,
    pub(crate) pid: u32,
}

/// Run-state file holding the [`MoveMarker`].
const MARKER_FILE: &str = "main-checkout-sync.json";
/// A marker whose live process is younger than this belongs to a move in
/// progress, not an interrupted one.
const MARKER_LIVE_MS: i64 = 2 * 60 * 60 * 1000;
/// Bound on each Git command of one move step, independent of the command's
/// own inspection deadline.
const MOVE_BUDGET: Duration = Duration::from_secs(30 * 60);
/// Changed paths one step may update.
pub(crate) const STEP_MAX_CHANGED_PATHS: usize = 2_000;
/// The background worker starts no further step after this long.
const WORKER_STEP_BUDGET: Duration = Duration::from_secs(10 * 60);
/// Steps one background attempt may take.
const WORKER_MAX_STEPS: usize = 64;

pub(crate) fn marker_path(main_root: &Path) -> std::path::PathBuf {
    main_root.join(".aethyme/run").join(MARKER_FILE)
}

pub(crate) fn read_marker(main_root: &Path) -> Result<Option<MoveMarker>, String> {
    match std::fs::read_to_string(marker_path(main_root)) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|error| format!("unreadable move marker: {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("unreadable move marker: {error}")),
    }
}

/// Create the marker; `Ok(false)` when one already exists.
fn write_marker_new(main_root: &Path, marker: &MoveMarker) -> std::io::Result<bool> {
    use std::io::Write as _;
    let directory = crate::file_lock::repository_run_directory(main_root)?;
    let text = serde_json::to_vec(marker).map_err(std::io::Error::other)?;
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join(MARKER_FILE))
    {
        Ok(mut file) => {
            file.write_all(&text)?;
            file.sync_all()?;
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

fn clear_marker(main_root: &Path) {
    std::fs::remove_file(marker_path(main_root)).ok();
}

/// What one journaled move step did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StepResult {
    Moved,
    /// Nothing changed; the marker is gone.
    Refused(String),
    /// Stopped between the tree and the ref update; the marker stays (the
    /// test hook's model of a process killed there).
    Interrupted,
    /// The checkout could not be proven back at either end; the marker stays.
    Unresolved(String),
}

fn first_line(error: &crate::GitError) -> String {
    error
        .to_string()
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(300)
        .collect()
}

/// Move the primary checkout one step, `from` to `to`, journaled: marker,
/// tree and index first, branch ref last (compare-and-swap). If the swap
/// loses, HEAD is re-read: at the target the move is done; unmoved, the swap
/// is retried once and otherwise the tree goes back by the same two-tree
/// merge; anywhere else the tree is left alone and the marker kept.
/// `between` runs after the tree update; returning false stops there, as a
/// killed process would (tests).
#[cfg(test)]
pub(crate) fn move_step(
    checkout: &GitRepo,
    main_root: &Path,
    branch: &str,
    from: &str,
    to: &str,
    between: &mut dyn FnMut() -> bool,
) -> StepResult {
    move_step_replacing(checkout, main_root, branch, from, to, &[], between)
}

/// [`move_step`], first putting each proven-generated file in `replace` back
/// to its committed content (after a backup), so Git's two-tree merge can
/// update it like any clean file. Each file's bytes are re-checked against
/// the proven blob immediately before; a change since the proof stops the
/// step with nothing replaced.
pub(crate) fn move_step_replacing(
    checkout: &GitRepo,
    main_root: &Path,
    branch: &str,
    from: &str,
    to: &str,
    replace: &[Replacement],
    between: &mut dyn FnMut() -> bool,
) -> StepResult {
    let marker = MoveMarker {
        schema_version: 1,
        branch: branch.to_string(),
        from: from.to_string(),
        to: to.to_string(),
        started_at: crate::clock::epoch_ms(),
        pid: std::process::id(),
    };
    match write_marker_new(main_root, &marker) {
        Ok(true) => {}
        Ok(false) => {
            return StepResult::Refused("another main-checkout move holds its marker".into());
        }
        Err(error) => {
            return StepResult::Refused(format!("could not write the move marker: {error}"));
        }
    }
    if checkout.head_commit().ok().as_deref() != Some(from) {
        clear_marker(main_root);
        return StepResult::Refused("HEAD moved before the update".into());
    }
    let backup = if replace.is_empty() {
        None
    } else {
        match replace_generated_files(checkout, main_root, replace) {
            Ok(backup) => Some(backup),
            Err(message) => {
                clear_marker(main_root);
                return StepResult::Refused(message);
            }
        }
    };
    let put_back = |checkout: &GitRepo| {
        backup
            .as_deref()
            .map(|backup| restore_generated_files(checkout, main_root, from, replace, backup))
            .unwrap_or_default()
    };
    if let Err(error) = checkout.update_tree_preserving_local_changes(from, to, MOVE_BUDGET) {
        // Git refuses before writing; prove that before dropping the marker,
        // since a killed or failed write could have stopped half way.
        return match classify_tree(checkout, main_root, from, to) {
            Ok(TreeState::AtFrom) => {
                let note = put_back(checkout);
                clear_marker(main_root);
                StepResult::Refused(format!("{}{note}", first_line(&error)))
            }
            _ => {
                // Files the replacement wrote and nothing changed since are
                // still safe to put back; the rest stays for a person.
                let note = put_back(checkout);
                StepResult::Unresolved(format!(
                    "the tree update failed part way and the checkout could not be proven unchanged: {}{note}",
                    first_line(&error)
                ))
            }
        };
    }
    if !between() {
        return StepResult::Interrupted;
    }
    match checkout.swap_branch_ref(branch, from, to, MOVE_BUDGET) {
        Ok(()) => {
            clear_marker(main_root);
            StepResult::Moved
        }
        // The swap lost: act on where HEAD actually is, never on where it
        // was expected to be.
        Err(swap) => match checkout.head_commit() {
            // Another writer (a person's pull, say) took HEAD to the same
            // target: the tree is already right for it.
            Ok(head) if head == to => {
                clear_marker(main_root);
                StepResult::Moved
            }
            // HEAD did not move (a transient ref lock): retry the swap once,
            // then move the tree back to match HEAD.
            Ok(head) if head == from => {
                if checkout
                    .swap_branch_ref(branch, from, to, MOVE_BUDGET)
                    .is_ok()
                {
                    clear_marker(main_root);
                    return StepResult::Moved;
                }
                match checkout.update_tree_preserving_local_changes(to, from, MOVE_BUDGET) {
                    Ok(()) => {
                        let note = put_back(checkout);
                        clear_marker(main_root);
                        StepResult::Refused(format!(
                            "the branch ref could not be moved, so the tree was moved back: {}{note}",
                            first_line(&swap)
                        ))
                    }
                    Err(error) => StepResult::Unresolved(format!(
                        "the branch ref could not be moved and the tree could not be moved back: {}",
                        first_line(&error)
                    )),
                }
            }
            // Anywhere else (another commit, or past the target): the tree
            // matches neither HEAD nor its start provably. Leave it and the
            // marker for a person.
            Ok(head) => StepResult::Unresolved(format!(
                "HEAD moved to {head} during the update, which is neither the move's start {from} nor its target {to}; the tree was left as the update wrote it"
            )),
            Err(error) => StepResult::Unresolved(format!(
                "the branch ref swap failed and HEAD could not be read: {}",
                first_line(&error)
            )),
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TreeState {
    /// Every path the move changes is at `to` in the index and on disk.
    AtTo,
    /// Every path the move changes is at `from` in the index and on disk.
    AtFrom,
    /// Neither.
    Partial,
}

/// Where the index and working tree stand on the paths a `from`→`to` move
/// changes. Paths the move does not change are local work either way.
pub(crate) fn classify_tree(
    checkout: &GitRepo,
    main_root: &Path,
    from: &str,
    to: &str,
) -> Result<TreeState, crate::GitError> {
    let changes = checkout.changed_between_with_status(from, to)?;
    let index_vs_to = checkout.index_paths_differing_from(to)?;
    let index_vs_from = checkout.index_paths_differing_from(from)?;
    let worktree = checkout.worktree_paths_differing_from_index()?;
    let on_disk = |path: &str| main_root.join(path).symlink_metadata().is_ok();
    let at_to = changes.iter().all(|(status, path)| {
        !index_vs_to.contains(path)
            && !worktree.contains(path)
            && (*status != b'D' || !on_disk(path))
    });
    if at_to {
        return Ok(TreeState::AtTo);
    }
    let at_from = changes.iter().all(|(status, path)| {
        !index_vs_from.contains(path)
            && !worktree.contains(path)
            && (*status != b'A' || !on_disk(path))
    });
    Ok(if at_from {
        TreeState::AtFrom
    } else {
        TreeState::Partial
    })
}

/// What resolving a found marker did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Recovery {
    /// The move was completed (`finished`) or the checkout proven untouched
    /// (`rolled_back`); the marker is gone.
    Cleared(&'static str),
    /// Left as found; the marker stays.
    Hold(SyncReason, String),
}

/// Resolve an interrupted move by the same non-destructive means: finish it
/// (the tree is provably at `to`: swap the ref) or drop it (the tree is
/// provably at `from`). Anything else stays as found.
pub(crate) fn resolve_marker(
    checkout: &GitRepo,
    main_root: &Path,
    marker: &MoveMarker,
) -> Recovery {
    if let Ok(Some(operation)) = checkout.in_progress_operation() {
        return Recovery::Hold(SyncReason::OperationInProgress, operation.to_string());
    }
    let now = crate::clock::epoch_ms();
    if marker.pid != std::process::id()
        && crate::broker::pid_alive(i64::from(marker.pid))
        && now.saturating_sub(marker.started_at) < MARKER_LIVE_MS
    {
        return Recovery::Hold(
            SyncReason::OperationInProgress,
            format!(
                "another main-checkout move (pid {}) is in progress",
                marker.pid
            ),
        );
    }
    let branch = checkout.current_branch().unwrap_or_default();
    if branch != marker.branch {
        return Recovery::Hold(
            SyncReason::Interrupted,
            format!(
                "an interrupted move of {} was found while the checkout is on {branch}",
                marker.branch
            ),
        );
    }
    let head = checkout.head_commit().unwrap_or_default();
    if head == marker.to {
        // The ref moves only after the tree, so the move completed.
        clear_marker(main_root);
        return Recovery::Cleared("finished");
    }
    if head != marker.from {
        return Recovery::Hold(
            SyncReason::Interrupted,
            format!(
                "an interrupted move from {} to {} was found with HEAD at {head}",
                marker.from, marker.to
            ),
        );
    }
    match classify_tree(checkout, main_root, &marker.from, &marker.to) {
        Ok(TreeState::AtTo) => {
            match checkout.swap_branch_ref(&marker.branch, &marker.from, &marker.to, MOVE_BUDGET) {
                Ok(()) => {
                    clear_marker(main_root);
                    Recovery::Cleared("finished")
                }
                Err(error) => Recovery::Hold(
                    SyncReason::Interrupted,
                    format!(
                        "the interrupted move's tree is complete but its ref could not be moved: {}",
                        first_line(&error)
                    ),
                ),
            }
        }
        Ok(TreeState::AtFrom) => {
            clear_marker(main_root);
            Recovery::Cleared("rolled_back")
        }
        Ok(TreeState::Partial) => Recovery::Hold(
            SyncReason::Interrupted,
            format!(
                "an interrupted move from {} to {} left some of its paths updated and others not",
                marker.from, marker.to
            ),
        ),
        Err(error) => Recovery::Hold(
            SyncReason::InspectionFailed,
            format!(
                "could not inspect an interrupted move: {}",
                first_line(&error)
            ),
        ),
    }
}

/// The commands that show an interrupted move, most useful first.
pub(crate) fn interrupted_commands(main_root: &Path, marker: Option<&MoveMarker>) -> Vec<String> {
    let quoted_root = crate::broker::shell_quote(&main_root.to_string_lossy());
    let quoted_marker = crate::broker::shell_quote(&marker_path(main_root).to_string_lossy());
    let mut commands = vec![
        format!("git -C {quoted_root} status --short --branch"),
        format!("git -C {quoted_root} rev-parse HEAD"),
        format!("cat {quoted_marker}"),
    ];
    if let Some(marker) = marker {
        commands.push(format!(
            "git -C {quoted_root} diff --stat {} {}",
            marker.from, marker.to
        ));
        commands.push(format!(
            "git -C {quoted_root} diff --cached --stat {}",
            marker.to
        ));
    }
    commands.push(format!(
        "once the checkout is back at one end of the move (its paths matching that commit), remove the marker: rm {quoted_marker}"
    ));
    commands
}

/// `main-checkout.interrupted`: a move's marker is present and its process is
/// gone. Reads one file.
fn interrupted_advice(main_root: &Path) -> Option<crate::StatusAdvice> {
    let (marker, detail) = match read_marker(main_root) {
        Ok(None) => return None,
        Ok(Some(marker)) => {
            let live = marker.pid != std::process::id()
                && crate::broker::pid_alive(i64::from(marker.pid))
                && crate::clock::epoch_ms().saturating_sub(marker.started_at) < MARKER_LIVE_MS;
            if live {
                return None;
            }
            let detail = format!(
                "move of {} from {} to {} started at {} by pid {}",
                marker.branch, marker.from, marker.to, marker.started_at, marker.pid
            );
            (Some(marker), detail)
        }
        Err(error) => (None, error),
    };
    Some(crate::StatusAdvice {
        id: INTERRUPTED_ADVICE_ID,
        severity: crate::StatusAdviceSeverity::Blocked,
        reason: "a main-checkout move was interrupted; no further move starts until it is resolved",
        summary: "an interrupted main-checkout move could not be proven finished or rolled back; inspect the checkout before anything commits there".into(),
        session_id: None,
        queue_entry_id: None,
        evidence: vec![detail, format!("marker: {}", marker_path(main_root).display())],
        commands: interrupted_commands(main_root, marker.as_ref()),
    })
}

fn fold(path: &str) -> String {
    path.to_lowercase()
}

fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/')
        .map(move |(index, _)| &path[..index])
}

fn overlapping_paths(changed: &[String], tracked: &[String], untracked: &[String]) -> Vec<String> {
    let changed_exact = changed
        .iter()
        .map(|path| fold(path))
        .collect::<std::collections::BTreeSet<_>>();
    let changed_dirs = changed
        .iter()
        .flat_map(|path| ancestors(path).map(fold).collect::<Vec<_>>())
        .collect::<std::collections::BTreeSet<_>>();
    let mut paths = std::collections::BTreeSet::new();
    for path in tracked {
        if changed_exact.contains(&fold(path)) {
            paths.insert(path.clone());
        }
    }
    for path in untracked {
        let folded = fold(path);
        // The update writes this path, writes a file where one of its parent
        // directories is, or needs this path as a directory.
        if changed_exact.contains(&folded)
            || changed_dirs.contains(&folded)
            || ancestors(&folded).any(|dir| changed_exact.contains(dir))
        {
            paths.insert(path.clone());
        }
    }
    paths.into_iter().collect()
}

/// A session adopted on the primary checkout counts as in use for this long
/// after its last recorded activity.
const ADOPTED_SESSION_ACTIVITY_WINDOW_MS: i64 = 30 * 60 * 1000;

/// A session adopted on the primary checkout that is in use, so the move
/// must wait for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionInUse {
    pub(crate) session_id: i64,
    /// `spawned_process_alive`, `holder_alive`, `holder_unknown`,
    /// `operation_in_progress` or `recent_activity`.
    pub(crate) why: &'static str,
    pub(crate) last_activity_at: i64,
}

/// Whether one session adopted on the primary checkout is in use: its spawned
/// process or recorded holder is alive, the process listing could not prove
/// the holder gone, an operation of it is unresolved, or it was active in
/// the last half hour. An idle session with no live holder is not: the
/// move's own guarantees (default branch only, strictly behind, no local
/// commits, overlap refusal, compare-and-swap, journal) protect its files.
pub(crate) fn adopted_session_in_use(
    spawned_process_alive: bool,
    holder: crate::session_holder::RecordedHolderLiveness,
    operation_pending: bool,
    last_activity_at: i64,
    now_ms: i64,
) -> Option<&'static str> {
    use crate::session_holder::RecordedHolderLiveness as Holder;
    if spawned_process_alive {
        return Some("spawned_process_alive");
    }
    match holder {
        Holder::Alive => return Some("holder_alive"),
        Holder::Unknown => return Some("holder_unknown"),
        Holder::Gone | Holder::Unbound => {}
    }
    if operation_pending {
        return Some("operation_in_progress");
    }
    if now_ms.saturating_sub(last_activity_at) < ADOPTED_SESSION_ACTIVITY_WINDOW_MS {
        return Some("recent_activity");
    }
    None
}

/// Open sessions whose worktree is this primary checkout.
fn sessions_in_checkout(
    store: &crate::BrokerStore,
    main_root: &Path,
) -> Result<Vec<crate::Session>, crate::BrokerError> {
    let canonical_root = main_root.canonicalize().ok();
    Ok(store
        .live_sessions()?
        .into_iter()
        .filter(|session| !session.status.is_closed())
        .filter(|session| {
            let path = Path::new(&session.worktree_path);
            path == main_root
                || path
                    .canonicalize()
                    .is_ok_and(|canonical| Some(canonical) == canonical_root)
        })
        .collect())
}

/// The first session adopted on this primary checkout that is in use.
/// `Err` when the broker database exists but cannot be read: the caller then
/// cannot rule out an agent working here and must not move it.
fn adopted_session_hold(main_root: &Path) -> Result<Option<SessionInUse>, ()> {
    let Ok(db) = crate::broker_db_path(main_root) else {
        return Err(());
    };
    if !db.exists() {
        return Ok(None);
    }
    let store = crate::BrokerStore::open_snapshot_in_repo(main_root).map_err(|_| ())?;
    let sessions = sessions_in_checkout(&store, main_root).map_err(|_| ())?;
    if sessions.is_empty() {
        return Ok(None);
    }
    let pending = store.pending_coordinated_operations().map_err(|_| ())?;
    let now = crate::clock::epoch_ms();
    let mut holders = crate::session_holder::RecordedHolderProcessTable::default();
    for session in sessions {
        let spawned = session.pid.is_some_and(crate::broker::pid_alive);
        let holder =
            crate::session_holder::recorded_holder_liveness(&store, session.id, &mut holders, true)
                .liveness;
        let operation = pending
            .iter()
            .any(|operation| operation.session_id == session.id);
        if let Some(why) =
            adopted_session_in_use(spawned, holder, operation, session.last_activity_at, now)
        {
            return Ok(Some(SessionInUse {
                session_id: session.id,
                why,
                last_activity_at: session.last_activity_at,
            }));
        }
        crate::phase_telemetry::add("main_checkout_idle_session_not_holding", Duration::ZERO);
    }
    Ok(None)
}

/// Sender name of the notes the sync leaves for adopted sessions.
const NOTE_SENDER: &str = "automation:main-checkout-sync";

/// After the primary checkout advanced from `from` to `to`, tell every open
/// session adopted on it, and move its diff base to `to` when its old base is
/// part of the default branch's history, so the upstream commits are never
/// counted as that session's work.
pub(crate) fn note_adopted_sessions(
    store: &mut crate::BrokerStore,
    checkout: &GitRepo,
    main_root: &Path,
    from: &str,
    to: &str,
) {
    let sessions = match sessions_in_checkout(store, main_root) {
        Ok(sessions) => sessions,
        Err(error) => {
            crate::warn_unrecorded(
                "find sessions adopted on the main checkout",
                Err::<(), _>(error),
            );
            return;
        }
    };
    let quoted_root = crate::broker::shell_quote(&main_root.to_string_lossy());
    for session in sessions {
        let rebasable = match session.diff_base.as_deref() {
            Some(base) => checkout.is_ancestor_checked(base, to).unwrap_or(false),
            None => true,
        };
        let rebased = rebasable
            && match store.set_session_diff_base(session.id, to) {
                Ok(()) => true,
                Err(error) => {
                    crate::warn_unrecorded(
                        "move an adopted session's diff base with the main checkout",
                        Err::<(), _>(error),
                    );
                    false
                }
            };
        let base_note = if rebased {
            format!(
                "Its diff base moved to {to}, so these commits are not counted as this session's work."
            )
        } else {
            "Its diff base is not in the default branch's history and was left as it was; check `broker status --session` before pushing.".to_string()
        };
        let message = format!(
            "The primary checkout this session was adopted on was fast-forwarded from {from} to {to} while the session was idle. Local changes were left as they were. {base_note} See what changed: git -C {quoted_root} log --oneline {from}..{to}"
        );
        crate::warn_unrecorded(
            "note the main-checkout advance to an adopted session",
            store
                .record_automation_note(
                    NOTE_SENDER,
                    session.id,
                    &message,
                    Some(&format!("main-checkout-advance:{from}:{to}")),
                )
                .map(|_| ()),
        );
        crate::phase_telemetry::add("main_checkout_adopted_session_noted", Duration::ZERO);
    }
}

/// The primary checkout's sync state as `status --json` reports it
/// (`main_checkout`) and as the broker records it after every attempt.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MainCheckoutStatus {
    pub branch: Option<String>,
    pub upstream_ref: Option<String>,
    pub head: Option<String>,
    pub upstream_head: Option<String>,
    /// Upstream commits the checkout lacks, as of the last attempt.
    pub behind: Option<u64>,
    /// Checkout commits the upstream lacks, as of the last attempt.
    pub ahead: Option<u64>,
    /// When an attempt last found the checkout at its upstream or moved it
    /// there (epoch ms).
    pub last_sync_at: Option<i64>,
    pub last_attempt_at: Option<i64>,
    /// `current`, `advanced` or `held`.
    pub last_result: Option<String>,
    /// Why the last attempt held the checkout.
    pub reason: Option<SyncReason>,
    pub detail: Option<String>,
    /// Up to ten paths in the update's way.
    #[serde(default)]
    pub blocking_paths: Vec<String>,
    #[serde(default)]
    pub blocking_paths_omitted: u64,
    /// The command that shows or resolves what held the checkout.
    pub next_command: Option<String>,
    /// What ran the last attempt: `broker.<command>` or `broker.worker`.
    pub trigger: Option<String>,
    /// The last successful fetch of the default branch by the timer lane.
    pub last_fetch_at: Option<i64>,
    #[serde(default)]
    pub fetch_failures: u32,
    pub fetch_error: Option<String>,
    /// When the current run of fetch failures began.
    pub fetch_failing_since: Option<i64>,
    /// No fetch is tried before this time after failures (backoff).
    pub next_fetch_at: Option<i64>,
    /// When the checkout was first seen behind since its last sync.
    pub behind_since: Option<i64>,
    /// The session adopted on the primary checkout that held the last
    /// attempt (`reason` `live_session`).
    pub blocking_session_id: Option<i64>,
}

/// The recorded state, `None` when no attempt has been recorded.
pub(crate) fn load_state(store: &crate::BrokerStore) -> Option<MainCheckoutStatus> {
    store
        .meta_get(STATE_META_KEY)
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str(&text).ok())
}

/// The recorded state, checked against the checkout's actual HEAD. The record
/// is the last attempt's, so a checkout moved by hand (or by another tool)
/// would keep reporting the old hold. When the recorded `head` differs from
/// the real one, re-measure against the already-fetched upstream (no fetch,
/// no checkout change) and record the truth: `current` with zero behind when
/// HEAD is at the upstream, else the new counts with the hold kept.
pub(crate) fn load_current_state(
    store: &crate::BrokerStore,
    main_root: &Path,
    now_ms: i64,
) -> Option<MainCheckoutStatus> {
    let recorded = load_state(store)?;
    if recorded.reason == Some(SyncReason::Detached) {
        // Someone may have put the checkout back on a branch since: look, so
        // the warning ends with its cause instead of at the next attempt.
        let _span = crate::phase_telemetry::span("main_checkout_state_refresh");
        let branch = GitRepo::discover(main_root)
            .ok()
            .and_then(|checkout| checkout.current_branch().ok())
            .filter(|branch| branch != "HEAD");
        if branch.is_none() {
            return Some(recorded);
        }
        let fresh = MainCheckoutStatus {
            branch,
            reason: None,
            detail: None,
            next_command: None,
            last_result: None,
            ..recorded
        };
        save_state(store, &fresh);
        return Some(fresh);
    }
    // An attempt that held before it read HEAD recorded none: nothing to
    // compare, so the record stands.
    let Some(recorded_head) = recorded.head.clone() else {
        return Some(recorded);
    };
    // An unresolved move marker is reported by its own advice; never read
    // past it as `current`.
    if marker_path(main_root).exists() {
        return Some(recorded);
    }
    let _span = crate::phase_telemetry::span("main_checkout_state_refresh");
    let Ok(checkout) = GitRepo::discover(main_root) else {
        return Some(recorded);
    };
    let Ok(actual) = checkout.head_commit() else {
        return Some(recorded);
    };
    if actual == recorded_head {
        return Some(recorded);
    }
    let mut fresh = recorded;
    fresh.head = Some(actual.clone());
    if let Ok(branch) = checkout.current_branch()
        && branch != "HEAD"
    {
        fresh.branch = Some(branch);
    }
    if let Some((upstream_ref, upstream_head)) = checkout.tracking_upstream() {
        fresh.upstream_ref = Some(upstream_ref);
        fresh.behind = checkout.commit_count_between(&actual, &upstream_head).ok();
        fresh.ahead = checkout.commit_count_between(&upstream_head, &actual).ok();
        fresh.upstream_head = Some(upstream_head.clone());
        if actual == upstream_head {
            fresh.behind = Some(0);
            fresh.ahead = Some(0);
            fresh.last_result = Some("current".into());
            fresh.reason = None;
            fresh.detail = None;
            fresh.next_command = None;
            fresh.blocking_paths.clear();
            fresh.blocking_paths_omitted = 0;
            fresh.blocking_session_id = None;
            fresh.last_sync_at = Some(now_ms);
            fresh.behind_since = None;
        } else if fresh.behind.unwrap_or(0) > 0 {
            fresh.behind_since.get_or_insert(now_ms);
        }
    }
    crate::phase_telemetry::add("main_checkout_state_refreshed", Duration::ZERO);
    save_state(store, &fresh);
    Some(fresh)
}

fn save_state(store: &crate::BrokerStore, state: &MainCheckoutStatus) {
    let saved = serde_json::to_string(state)
        .map_err(|error| error.to_string())
        .and_then(|text| {
            store
                .meta_set(STATE_META_KEY, &text)
                .map_err(|error| error.to_string())
        });
    crate::warn_unrecorded("record the main-checkout sync state", saved);
}

/// Fold one attempt into the recorded state.
pub(crate) fn apply_attempt(
    mut state: MainCheckoutStatus,
    attempt: &Attempt,
    trigger: &str,
    now_ms: i64,
) -> MainCheckoutStatus {
    let observed = &attempt.observed;
    state.branch = observed.branch.clone();
    state.upstream_ref = observed.upstream_ref.clone();
    state.head = observed.head.clone();
    state.upstream_head = observed.upstream_head.clone();
    state.behind = observed.behind;
    state.ahead = observed.ahead;
    state.last_attempt_at = Some(now_ms);
    state.trigger = Some(trigger.to_string());
    state.blocking_paths.clear();
    state.blocking_paths_omitted = 0;
    state.blocking_session_id = observed.blocking_session_id;
    let hold = match &attempt.outcome {
        SyncOutcome::Held(hold) => {
            state.last_result = Some("held".into());
            Some(hold)
        }
        SyncOutcome::Advanced { remaining, .. } => {
            state.last_result = Some("advanced".into());
            remaining.as_ref()
        }
        SyncOutcome::Current => {
            state.last_result = Some("current".into());
            None
        }
        SyncOutcome::NoUpstream => {
            state.last_result = Some("no_upstream".into());
            None
        }
    };
    if state.behind == Some(0) {
        state.last_sync_at = Some(now_ms);
    }
    // `behind_since` marks when the checkout first fell behind: it survives a
    // change of hold reason and an attempt that could not observe the count
    // (an early hold such as a live session), and is cleared only by a
    // measurement that finds the checkout current.
    if state.behind.unwrap_or(0) > 0 {
        state.behind_since.get_or_insert(now_ms);
    } else if state.behind == Some(0) || attempt.outcome == SyncOutcome::NoUpstream {
        state.behind_since = None;
    }
    match hold {
        None => {
            state.reason = None;
            state.detail = None;
            state.next_command = None;
        }
        Some(hold) => {
            state.reason = Some(hold.reason);
            state.detail = Some(hold.message.clone());
            state.next_command = Some(hold.command.clone());
            state.blocking_paths = hold
                .paths
                .iter()
                .take(BLOCKING_PATH_LIMIT)
                .cloned()
                .collect();
            state.blocking_paths_omitted =
                hold.paths.len().saturating_sub(BLOCKING_PATH_LIMIT) as u64;
        }
    }
    state
}

/// Record phase metrics for one attempt.
fn record_attempt_telemetry(attempt: &Attempt, trigger: &str, extra: serde_json::Value) {
    crate::phase_telemetry::add("main_checkout_sync_attempt", Duration::ZERO);
    let (result, reason, commits) = match &attempt.outcome {
        SyncOutcome::Current => ("current", None, 0),
        SyncOutcome::Advanced {
            commits, remaining, ..
        } => (
            "advanced",
            remaining.as_ref().map(|hold| hold.reason),
            *commits,
        ),
        SyncOutcome::Held(hold) => ("held", Some(hold.reason), 0),
        SyncOutcome::NoUpstream => ("no_upstream", None, 0),
    };
    crate::phase_telemetry::add(
        match result {
            "current" => "main_checkout_sync_current",
            "advanced" => "main_checkout_sync_advanced",
            "no_upstream" => "main_checkout_sync_no_upstream",
            _ => reason.map_or("main_checkout_sync_held", SyncReason::counter),
        },
        Duration::ZERO,
    );
    if result == "advanced"
        && let Some(reason) = reason
    {
        crate::phase_telemetry::add(reason.counter(), Duration::ZERO);
    }
    let mut details = serde_json::json!({
        "trigger": trigger,
        "result": result,
        "reason": reason.map(SyncReason::as_str),
        "commits_advanced": commits,
        "behind": attempt.observed.behind,
        "local_changes": attempt.observed.local_changes,
        "broker_paths_ignored": attempt.observed.broker_paths_ignored,
        "overlap_check_ms": attempt.overlap_check.map(|d| d.as_millis() as u64),
        "fast_forward_ms": attempt.fast_forward.map(|d| d.as_millis() as u64),
    });
    if let (Some(details), Some(extra)) = (details.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            details.insert(key.clone(), value.clone());
        }
    }
    crate::phase_telemetry::attach("main_checkout_sync", details);
}

/// The attempt the everyday commands make before they run in the primary
/// checkout: no fetch, no lock wait, at most one bounded step. `status` is
/// read-only and moves only a clean checkout, as before; the mutating
/// commands also move one with unrelated local changes. Records the result
/// when the broker database exists and returns the attempt for the caller.
pub(crate) fn foreground_attempt(checkout: &GitRepo, main_root: &Path, trigger: &str) -> Attempt {
    let (config, _) = load_config(main_root);
    let allow_dirty = trigger != "broker.status";
    let attempt = attempt(
        checkout,
        main_root,
        AttemptOptions::foreground(&config, allow_dirty),
    );
    record_attempt_telemetry(&attempt, trigger, serde_json::json!({}));
    let database_exists = crate::broker_db_path(main_root).is_ok_and(|db| db.exists());
    if database_exists && let Ok(mut store) = crate::BrokerStore::open_in_repo(main_root) {
        if let SyncOutcome::Advanced { from, to, .. } = &attempt.outcome {
            note_adopted_sessions(&mut store, checkout, main_root, from, to);
        }
        let state = apply_attempt(
            load_state(&store).unwrap_or_default(),
            &attempt,
            trigger,
            crate::clock::epoch_ms(),
        );
        save_state(&store, &state);
    }
    attempt
}

/// Claim the timer slot for a launcher: true at most once per interval per
/// repository (compare-and-set on the due time), and only while the timer
/// is enabled. The claim leaves a durable request the worker lane serves.
pub(crate) fn claim_timer_slot(store: &crate::BrokerStore, main_root: &Path, now_ms: i64) -> bool {
    let current = match store.meta_get(DUE_META_KEY) {
        Ok(value) => value,
        Err(_) => return false,
    };
    if current
        .as_deref()
        .and_then(|value| value.parse::<i64>().ok())
        .is_some_and(|due| due > now_ms)
    {
        return false;
    }
    let (config, _) = load_config(main_root);
    let Some(interval) = config.interval_ms() else {
        return false;
    };
    let next = now_ms.saturating_add(interval).to_string();
    if !store
        .meta_compare_and_set(DUE_META_KEY, current.as_deref(), &next)
        .unwrap_or(false)
    {
        return false;
    }
    crate::warn_unrecorded(
        "request the main-checkout sync lane",
        store.meta_set(REQUEST_META_KEY, &now_ms.to_string()),
    );
    true
}

/// Take a pending timer request: true once per request.
fn take_timer_request(store: &crate::BrokerStore) -> bool {
    let Ok(Some(current)) = store.meta_get(REQUEST_META_KEY) else {
        return false;
    };
    if current.is_empty() {
        return false;
    }
    store
        .meta_compare_and_set(REQUEST_META_KEY, Some(&current), "")
        .unwrap_or(false)
}

fn fetch_backoff_ms(config: &SyncConfig, failures: u32) -> i64 {
    let base = config.interval_ms().unwrap_or(15 * 60_000).max(60_000);
    base.saturating_mul(1_i64 << failures.min(10))
        .min(FETCH_BACKOFF_MAX_MS)
}

/// What one timer lane run did. The worker records it through phase
/// telemetry; the fields are read by the tests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct LaneReport {
    pub(crate) ran: bool,
    pub(crate) fetch_attempted: bool,
    pub(crate) fetch_failed: bool,
    pub(crate) yielded_to_foreground: bool,
    pub(crate) outcome: Option<SyncOutcome>,
    pub(crate) litter: LitterSweep,
}

/// The detached worker's timer lane: when a launcher claimed the slot, sweep
/// the broker's own litter, fetch the default branch once (with backoff
/// after failures), then attempt the fast-forward under a nonblocking
/// lifecycle claim that yields to any queued foreground command. Runs on the
/// worker's own thread: Git deadlines are thread-local.
pub(crate) fn run_timer_lane(
    store: &mut crate::BrokerStore,
    main_root: &Path,
    now_ms: i64,
) -> LaneReport {
    let mut report = LaneReport::default();
    if !take_timer_request(store) {
        return report;
    }
    let (config, _) = load_config(main_root);
    if !config.auto_sync {
        return report;
    }
    report.ran = true;
    let litter_started = Instant::now();
    report.litter = {
        let _span = crate::phase_telemetry::span("main_checkout_litter_sweep");
        sweep_broker_litter(main_root, SystemTime::now())
    };
    let litter_ms = litter_started.elapsed().as_millis() as u64;
    let Ok(checkout) = GitRepo::discover(main_root) else {
        return report;
    };
    let mut state = load_state(store).unwrap_or_default();
    let mut fetch_ms = None;
    if let Some(default) = crate::session_push::tracked_default(&checkout)
        && state.next_fetch_at.is_none_or(|next| next <= now_ms)
    {
        report.fetch_attempted = true;
        let started = Instant::now();
        let fetched = {
            let _span = crate::phase_telemetry::span("main_checkout_fetch");
            checkout.fetch_default_branch_for_sync(
                &default.remote,
                &default.branch,
                crate::git::git_timeout().min(FETCH_BUDGET_MAX),
            )
        };
        fetch_ms = Some(started.elapsed().as_millis() as u64);
        match fetched {
            Ok(()) => {
                state.last_fetch_at = Some(now_ms);
                state.fetch_failures = 0;
                state.fetch_error = None;
                state.next_fetch_at = None;
                state.fetch_failing_since = None;
            }
            Err(error) => {
                report.fetch_failed = true;
                state.fetch_failures = state.fetch_failures.saturating_add(1);
                state.fetch_failing_since.get_or_insert(now_ms);
                state.fetch_error = Some(
                    error
                        .to_string()
                        .lines()
                        .next()
                        .unwrap_or("unknown error")
                        .chars()
                        .take(200)
                        .collect(),
                );
                state.next_fetch_at =
                    Some(now_ms.saturating_add(fetch_backoff_ms(&config, state.fetch_failures)));
                crate::phase_telemetry::add("main_checkout_fetch_failed", Duration::ZERO);
            }
        }
    }
    let lock =
        match crate::file_lock::try_acquire_repository_lifecycle_lock(main_root, LIFECYCLE_LANE) {
            Ok(Some(lock)) => lock,
            Ok(None) | Err(_) => {
                // A foreground command waits or holds the lock: skip quietly and
                // keep the request for the next worker run.
                report.yielded_to_foreground = true;
                crate::phase_telemetry::add("main_checkout_sync_yielded", Duration::ZERO);
                crate::warn_unrecorded(
                    "keep the main-checkout sync request",
                    store.meta_set(REQUEST_META_KEY, &now_ms.to_string()),
                );
                save_state(store, &state);
                return report;
            }
        };
    let attempt = attempt(&checkout, main_root, AttemptOptions::worker(&config));
    drop(lock);
    record_attempt_telemetry(
        &attempt,
        "broker.worker",
        serde_json::json!({
            "fetch_ms": fetch_ms,
            "fetch_failed": report.fetch_failed,
            "litter_sweep_ms": litter_ms,
            "litter_swept": report.litter.swept,
            "litter_kept_by_reason": report.litter.kept_by_reason,
        }),
    );
    if let SyncOutcome::Advanced { from, to, .. } = &attempt.outcome {
        note_adopted_sessions(store, &checkout, main_root, from, to);
    }
    let state = apply_attempt(state, &attempt, "broker.worker", now_ms);
    save_state(store, &state);
    report.outcome = Some(attempt.outcome);
    report
}

/// Whether the recorded state calls for the `main-checkout.behind` advice,
/// and the reason class to show.
fn behind_verdict(
    state: &MainCheckoutStatus,
    config: &SyncConfig,
    now_ms: i64,
) -> Option<&'static str> {
    if left_its_branch(state) {
        return Some(SyncReason::Detached.as_str());
    }
    let behind = state.behind.unwrap_or(0);
    let threshold = config.threshold_ms();
    let since = state.last_sync_at.or(state.behind_since);
    let stale = since.is_some_and(|at| now_ms.saturating_sub(at) > threshold);
    // A fetch failing since the last success (or since it began failing,
    // when none succeeded yet) for longer than the threshold.
    let fetch_stale = state.fetch_failures > 0
        && state
            .last_fetch_at
            .or(state.fetch_failing_since)
            .is_some_and(|at| now_ms.saturating_sub(at) > threshold);
    let over = behind > config.behind_threshold_commits || (behind > 0 && stale);
    if !over && !fetch_stale {
        return None;
    }
    Some(match state.reason {
        Some(reason) => reason.as_str(),
        None if fetch_stale => SyncReason::FetchFailed.as_str(),
        None if !config.auto_sync => SyncReason::Disabled.as_str(),
        None => "not_attempted",
    })
}

/// A hold the owner chose or that the next attempt will replace is never a
/// stuck one: sync switched off, another branch checked out, `status`
/// leaving a dirty checkout to the background sync.
fn escalates(reason: SyncReason) -> bool {
    !matches!(
        reason,
        SyncReason::Disabled | SyncReason::NotOnDefaultBranch | SyncReason::DeferredToBackground
    )
}

/// Whether a checkout the broker used to keep in step is now on no branch. A
/// sync that finds it detached stops before it can count commits, so every
/// threshold on them would stay silent for good. Readers first rule out one
/// that JJ keeps detached on purpose ([`detached_by_jj`]).
fn left_its_branch(state: &MainCheckoutStatus) -> bool {
    state.reason == Some(SyncReason::Detached) && state.last_sync_at.is_some()
}

/// Whether JJ, not a person, detached the checkout. JJ works on a colocated
/// checkout with HEAD detached and records each move in HEAD's reflog.
fn detached_by_jj(checkout: &GitRepo) -> bool {
    checkout
        .last_head_move()
        .is_some_and(|subject| subject == "export from jj")
}

/// [`detached_by_jj`] for a recorded state: no Git unless it says detached.
fn state_detached_by_jj(state: &MainCheckoutStatus, main_root: &Path) -> bool {
    left_its_branch(state)
        && GitRepo::discover(main_root).is_ok_and(|checkout| detached_by_jj(&checkout))
}

/// What the checkout is doing while on no branch, and the command that puts
/// it back on its default branch, when that branch is known. The switch
/// refuses rather than overwrite local changes, and while a merge or rebase
/// is unfinished.
fn left_branch_recovery(main_root: &Path) -> (String, Option<String>) {
    let checkout = GitRepo::discover(main_root).ok();
    let operation = checkout
        .as_ref()
        .and_then(|checkout| checkout.in_progress_operation().ok().flatten())
        .map_or_else(String::new, |operation| format!(", and {operation} there"));
    let branch = checkout
        .as_ref()
        .and_then(GitRepo::upstream_default)
        .and_then(|(upstream, _)| upstream.split_once('/').map(|(_, name)| name.to_string()));
    (
        operation,
        branch.map(|branch| {
            format!(
                "git -C {} switch {}",
                crate::broker::shell_quote(&main_root.to_string_lossy()),
                crate::broker::shell_quote(&branch)
            )
        }),
    )
}

/// How long a stuck checkout has been held, when it is stuck: behind its
/// upstream, held for a reason that does not resolve itself, and either
/// behind for more than `stuck_hold_hours` (measured from `behind_since`,
/// which marks the first time it fell behind, not the last attempt) or more
/// than `stuck_behind_commits` commits behind.
fn stuck_verdict(state: &MainCheckoutStatus, config: &SyncConfig, now_ms: i64) -> Option<i64> {
    if left_its_branch(state) {
        return Some(
            state
                .last_sync_at
                .map_or(0, |at| now_ms.saturating_sub(at).max(0)),
        );
    }
    let behind = state.behind.unwrap_or(0);
    let reason = state.reason?;
    if behind == 0 || !escalates(reason) || state.last_result.as_deref() != Some("held") {
        return None;
    }
    let held_ms = state
        .behind_since
        .map_or(0, |since| now_ms.saturating_sub(since));
    (held_ms > config.stuck_hold_ms() || behind > config.stuck_behind_commits).then_some(held_ms)
}

/// The recovery commands for a stuck checkout. For the holds that only a
/// person's local work causes (local changes in the update's way, commits of
/// its own) one command does the whole recovery: it saves every commit and
/// local change to a rescue branch and bundle, then moves the checkout. It
/// plans first and changes nothing without `--apply`; it works from any
/// worktree of the repository.
fn stuck_recovery_commands(state: &MainCheckoutStatus) -> Vec<String> {
    match state.reason {
        Some(SyncReason::LocalChangesOverlap | SyncReason::LocalCommits) => vec![
            format!("{RESCUE_COMMAND}   # plan: what would be saved and moved; changes nothing"),
            format!(
                "{RESCUE_COMMAND} --apply   # saves every commit and local change to a rescue branch and a bundle, then moves the checkout to its upstream"
            ),
        ],
        _ => Vec::new(),
    }
}

/// The rescue command, as advice prints it.
pub(crate) const RESCUE_COMMAND: &str = "aethyme broker advanced main-checkout rescue";

fn human_age(ms: i64) -> String {
    let minutes = ms.max(0) / 60_000;
    if minutes < 120 {
        format!("{minutes} min")
    } else if minutes < 48 * 60 {
        format!("{} h", minutes / 60)
    } else {
        format!("{} d", minutes / (24 * 60))
    }
}

/// `main-checkout.behind`: the primary checkout is behind its default branch
/// by more than the configured threshold, or the timer lane's fetch has been
/// failing that long. Read from the recorded state; Git is asked only to refresh
/// a HEAD that moved, and about a checkout recorded on no branch.
pub(crate) fn status_advice(
    store: &crate::BrokerStore,
    main_root: &Path,
    now_ms: i64,
) -> Vec<crate::StatusAdvice> {
    interrupted_advice(main_root)
        .into_iter()
        .chain(behind_advice(store, main_root, now_ms))
        .collect()
}

fn behind_advice(
    store: &crate::BrokerStore,
    main_root: &Path,
    now_ms: i64,
) -> Option<crate::StatusAdvice> {
    let state = load_current_state(store, main_root, now_ms)?;
    if state_detached_by_jj(&state, main_root) {
        return None;
    }
    let (config, config_problem) = load_config(main_root);
    let reason = behind_verdict(&state, &config, now_ms)?;
    let stuck = stuck_verdict(&state, &config, now_ms);
    let root_text = main_root.to_string_lossy().into_owned();
    let quoted_root = crate::broker::shell_quote(&root_text);
    let upstream = state
        .upstream_ref
        .clone()
        .unwrap_or_else(|| "its upstream".into());
    let behind = state.behind.unwrap_or(0);
    let since = state
        .last_sync_at
        .map(|at| format!("last synced {} ago", human_age(now_ms - at)))
        .unwrap_or_else(|| "never synced by the broker".into());
    let path_count = state.blocking_paths.len() as u64 + state.blocking_paths_omitted;
    let stuck_prefix = stuck.map_or_else(String::new, |held_ms| {
        format!(
            "main checkout is stuck: held ({reason}) for {} and {behind} commit(s) behind {upstream}; it does not move by itself. ",
            human_age(held_ms)
        )
    });
    let detached = left_its_branch(&state).then(|| left_branch_recovery(main_root));
    let summary = if let Some((operation, _)) = &detached {
        format!(
            "main checkout is on no branch (detached){operation}, so it no longer follows its default branch ({since}). Someone switched it by hand or by mistake: ask its owner before restoring it, and read code in your session worktree, not the main checkout"
        )
    } else {
        format!(
            "{stuck_prefix}main checkout is {behind} commit(s) behind {upstream} ({since}); held: {reason}{}. Read code in your session worktree, not the main checkout",
            if path_count > 0 {
                format!(
                    " by {path_count} path(s): {}{}",
                    state.blocking_paths.join(", "),
                    if state.blocking_paths_omitted > 0 {
                        format!(" (and {} more)", state.blocking_paths_omitted)
                    } else {
                        String::new()
                    }
                )
            } else if let (Some(_), Some(detail)) = (state.blocking_session_id, &state.detail) {
                format!(": {detail}")
            } else {
                String::new()
            }
        )
    };
    let mut evidence = vec![
        format!("checkout: {root_text}"),
        format!("branch: {}", state.branch.as_deref().unwrap_or("unknown")),
        format!(
            "behind: {behind}; ahead: {}",
            state.ahead.map_or("unknown".into(), |n| n.to_string())
        ),
        format!("reason: {reason}"),
    ];
    if let Some(at) = state.last_sync_at {
        evidence.push(format!("last_sync_at: {at}"));
    }
    if let Some(at) = state.last_attempt_at {
        evidence.push(format!(
            "last_attempt_at: {at} ({})",
            state.trigger.as_deref().unwrap_or("unknown trigger")
        ));
    }
    if let Some(detail) = &state.detail {
        evidence.push(format!("detail: {detail}"));
    }
    if let Some(session) = state.blocking_session_id {
        evidence.push(format!("blocking session: {session}"));
    }
    for path in &state.blocking_paths {
        evidence.push(format!("blocking path: {path}"));
    }
    if state.blocking_paths_omitted > 0 {
        evidence.push(format!(
            "blocking paths not listed: {}",
            state.blocking_paths_omitted
        ));
    }
    if state.fetch_failures > 0 {
        evidence.push(format!(
            "fetch failures in a row: {}{}",
            state.fetch_failures,
            state
                .fetch_error
                .as_deref()
                .map(|error| format!(" ({error})"))
                .unwrap_or_default()
        ));
    }
    if let Some(problem) = config_problem {
        evidence.push(format!("config: {problem}"));
    }
    let mut commands = Vec::new();
    if let Some(command) = &state.next_command {
        commands.push(command.clone());
    }
    if let Some((_, Some(command))) = detached {
        commands.push(command);
    }
    match reason {
        "local_changes_overlap" if !state.blocking_paths.is_empty() => {
            commands.push(format!(
                "git -C {quoted_root} diff --stat -- {}",
                state
                    .blocking_paths
                    .iter()
                    .map(|path| crate::broker::shell_quote(path.as_str()))
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
        }
        "fetch_failed" => {
            if let Some((remote, branch)) = upstream.split_once('/') {
                commands.push(format!(
                    "git -C {quoted_root} fetch {} {}",
                    crate::broker::shell_quote(remote),
                    crate::broker::shell_quote(branch)
                ));
            }
        }
        "disabled" => {
            commands.push("set [main_checkout] auto_sync = true in .aethyme/config.toml".into())
        }
        "live_session" => {
            if let Some(session) = state.blocking_session_id {
                commands.push(format!("aethyme broker status --session {session}"));
                commands.push(format!(
                    "aethyme broker finish --session {session}   # once that session's work is done, so the checkout can move"
                ));
            }
        }
        _ => {}
    }
    if stuck.is_some() {
        commands.extend(stuck_recovery_commands(&state));
        if reason == "local_changes_overlap" && !state.blocking_paths.is_empty() {
            evidence.push(format!(
                "if these paths are regenerable output, declare them as owner policy instead: [main_checkout] regenerable_outputs = [{}] in .aethyme/config.toml",
                state
                    .blocking_paths
                    .iter()
                    .map(|path| format!("{path:?}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        evidence.push(format!(
            "stuck: held at least {} (thresholds: {} h, {} commits; [main_checkout] stuck_hold_hours, stuck_behind_commits)",
            stuck.map_or_else(String::new, human_age),
            config.stuck_hold_hours,
            config.stuck_behind_commits
        ));
    }
    commands.push("aethyme broker status --full --json".into());
    let mut seen = std::collections::BTreeSet::new();
    commands.retain(|command| seen.insert(command.clone()));
    Some(crate::StatusAdvice {
        id: ADVICE_ID,
        severity: if stuck.is_some() {
            crate::StatusAdviceSeverity::Blocked
        } else {
            crate::StatusAdviceSeverity::Warning
        },
        reason: if left_its_branch(&state) {
            "the primary checkout was moved off its branch, so it no longer follows the remote default branch and tools that expect a branch there can refuse to run"
        } else if stuck.is_some() {
            "the primary checkout is held and trails its remote default branch past the stuck threshold; it will not move until its hold is resolved"
        } else {
            "the primary checkout trails its remote default branch, so anything reading it sees stale code"
        },
        summary,
        session_id: None,
        queue_entry_id: None,
        evidence,
        commands,
    })
}

/// What the agent hook tells an agent when the primary checkout is stuck
/// (advice `main-checkout.behind` at severity `blocked`): the hold reason and
/// where the recovery commands are. Stable text, so it is delivered once and
/// again only when the reason changes.
pub(crate) fn stuck_notice(
    store: &crate::BrokerStore,
    main_root: &Path,
    now_ms: i64,
) -> Option<serde_json::Value> {
    let state = load_current_state(store, main_root, now_ms)?;
    let (config, _) = load_config(main_root);
    stuck_verdict(&state, &config, now_ms)?;
    if state_detached_by_jj(&state, main_root) {
        return None;
    }
    Some(serde_json::json!({
        "advice": ADVICE_ID,
        "reason": state.reason.map_or("held", SyncReason::as_str),
    }))
}

/// The one line `broker start` prints when the primary checkout left its
/// branch, or is behind by more than the threshold. Measures the commit count fresh (start has just
/// fetched the default branch); the time since the last sync comes from the
/// recorded state.
pub(crate) fn start_reminder(
    store: &crate::BrokerStore,
    main_root: &Path,
    now_ms: i64,
) -> Option<String> {
    let checkout = GitRepo::discover(main_root).ok()?;
    let state = load_state(store).unwrap_or_default();
    if state.last_sync_at.is_some()
        && checkout.current_branch().is_ok_and(|name| name == "HEAD")
        && !detached_by_jj(&checkout)
    {
        let (operation, command) = left_branch_recovery(main_root);
        let restore = command
            .map(|command| format!(", who can restore it with `{command}`"))
            .unwrap_or_default();
        return Some(format!(
            "warning: the main checkout {} is on no branch (detached){operation}, so it no longer follows its default branch; work in your session worktree, and tell the owner{restore} (details: aethyme broker status --full --json)",
            main_root.display(),
        ));
    }
    let (upstream, upstream_commit) = checkout.upstream_default()?;
    let head = checkout.head_commit().ok()?;
    if head == upstream_commit {
        return None;
    }
    let behind = checkout
        .commit_count_between(&head, &upstream_commit)
        .ok()?;
    let (config, _) = load_config(main_root);
    let mut probe = state.clone();
    probe.reason = None;
    probe.behind = Some(behind);
    probe.fetch_failures = 0;
    behind_verdict(&probe, &config, now_ms)?;
    Some(format!(
        "note: the main checkout {} is {behind} commit(s) behind {upstream}{}; read code in your session worktree, not the main checkout (details: aethyme broker status --full --json)",
        main_root.display(),
        state
            .last_sync_at
            .map(|at| format!(" (last synced {} ago)", human_age(now_ms - at)))
            .unwrap_or_default()
    ))
}

/// What one litter sweep removed and kept.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LitterSweep {
    pub(crate) swept: u64,
    /// Litter left in place, counted per reason.
    pub(crate) kept_by_reason: BTreeMap<&'static str, u64>,
    /// `.aethyme/`-relative names of what was left, for diagnostics.
    pub(crate) kept: Vec<String>,
}

impl LitterSweep {
    fn keep(&mut self, name: &str, reason: &'static str) {
        *self.kept_by_reason.entry(reason).or_default() += 1;
        if self.kept.len() < BLOCKING_PATH_LIMIT {
            self.kept.push(format!("{name}: {reason}"));
        }
    }
}

/// Count `n` occurrences of `name` in the command's phase metrics.
fn add_count(name: &'static str, n: u64) {
    for _ in 0..n.min(10_000) {
        crate::phase_telemetry::add(name, Duration::ZERO);
    }
}

fn age_of(metadata: &std::fs::Metadata, now: SystemTime) -> Option<Duration> {
    now.duration_since(metadata.modified().ok()?).ok()
}

/// Remove the broker's own leftovers from `<main_root>/.aethyme/`, bounded
/// and failing closed:
///
/// - `.gc.lock.<pid>.<nanos>`: the PID file `GcLock::acquire` stages and
///   hard-links into place, then removes. It leaks only when its process is
///   killed in between. Removed when older than an hour (by its name and its
///   modification time), its PID is dead or names a process that started
///   after the file was written (a reused PID), and `gc.lock` does not name
///   that same live process.
/// - `.operator-<release>-maintenance-hold-<n>-<hex>/`: a maintenance hold an
///   operator workflow leaves beside the broker's state. Removed only when
///   its `manifest.json` says `phase: complete` for this repository, it has
///   been complete for a day, and it holds nothing but that manifest and its
///   `item-<n>.json` records. No broker operation references these
///   directories, so a complete manifest is the release marker.
///
/// Anything else, any entry that is not a plain file or directory, and
/// anything that cannot be proven is left and reported.
pub(crate) fn sweep_broker_litter(main_root: &Path, now: SystemTime) -> LitterSweep {
    let mut sweep = LitterSweep::default();
    let state = main_root.join(".aethyme");
    let Ok(entries) = std::fs::read_dir(&state) else {
        return sweep;
    };
    let gc_lock_holder = std::fs::read_to_string(state.join("gc.lock"))
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok());
    for entry in entries.flatten().take(LITTER_SCAN_LIMIT) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if let Some((pid, nanos)) = parse_gc_lock_staging_name(&name) {
            match judge_gc_lock_staging(&path, pid, nanos, gc_lock_holder, now) {
                Ok(()) => match std::fs::remove_file(&path) {
                    Ok(()) => sweep.swept += 1,
                    Err(_) => sweep.keep(&name, "remove_failed"),
                },
                Err(reason) => sweep.keep(&name, reason),
            }
        } else if is_maintenance_hold_name(&name) {
            match judge_maintenance_hold(&path, main_root, now) {
                Ok(files) => {
                    let removed = files.iter().all(|file| std::fs::remove_file(file).is_ok())
                        && std::fs::remove_dir(&path).is_ok();
                    if removed {
                        sweep.swept += 1;
                    } else {
                        sweep.keep(&name, "remove_failed");
                    }
                }
                Err(reason) => sweep.keep(&name, reason),
            }
        }
    }
    add_count("main_checkout_litter_swept", sweep.swept);
    for (reason, count) in &sweep.kept_by_reason {
        add_count(
            match *reason {
                "pid_alive" => "main_checkout_litter_kept_pid_alive",
                "too_young" => "main_checkout_litter_kept_too_young",
                "lock_held" => "main_checkout_litter_kept_lock_held",
                "hold_incomplete" => "main_checkout_litter_kept_hold_incomplete",
                "hold_recent" => "main_checkout_litter_kept_hold_recent",
                "unknown_content" => "main_checkout_litter_kept_unknown_content",
                "remove_failed" => "main_checkout_litter_kept_remove_failed",
                _ => "main_checkout_litter_kept_other",
            },
            *count,
        );
    }
    sweep
}

fn judge_gc_lock_staging(
    path: &Path,
    pid: u32,
    created_nanos: u128,
    gc_lock_holder: Option<u32>,
    now: SystemTime,
) -> Result<(), &'static str> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| "unreadable")?;
    if !metadata.file_type().is_file() {
        return Err("not_a_file");
    }
    let created = SystemTime::UNIX_EPOCH
        + Duration::from_nanos(u64::try_from(created_nanos).map_err(|_| "unreadable")?);
    let named_age = now.duration_since(created).unwrap_or_default();
    let modified_age = age_of(&metadata, now).unwrap_or_default();
    if named_age <= GC_LOCK_STAGING_MAX_AGE || modified_age <= GC_LOCK_STAGING_MAX_AGE {
        return Err("too_young");
    }
    let alive = crate::broker::pid_alive(i64::from(pid));
    if alive && gc_lock_holder == Some(pid) {
        return Err("lock_held");
    }
    if alive {
        // A live PID is the creator unless the process provably started
        // after the file was written (a reused PID). Where the start time is
        // unknown, the live process is taken for the creator.
        let created_ms = i64::try_from(created_nanos / 1_000_000).unwrap_or(i64::MAX);
        let reused = i32::try_from(pid)
            .ok()
            .and_then(crate::gates::process_started_at_ms)
            .is_some_and(|started| started > created_ms);
        if !reused {
            return Err("pid_alive");
        }
    }
    Ok(())
}

/// The files to remove when the hold directory at `path` may go.
fn judge_maintenance_hold(
    path: &Path,
    main_root: &Path,
    now: SystemTime,
) -> Result<Vec<std::path::PathBuf>, &'static str> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| "unreadable")?;
    if !metadata.file_type().is_dir() {
        return Err("not_a_directory");
    }
    let mut files = Vec::new();
    let mut newest = Duration::MAX;
    let mut manifest = None;
    for entry in std::fs::read_dir(path).map_err(|_| "unreadable")? {
        let entry = entry.map_err(|_| "unreadable")?;
        if files.len() >= HOLD_FILE_LIMIT {
            return Err("unknown_content");
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let file_metadata = std::fs::symlink_metadata(entry.path()).map_err(|_| "unreadable")?;
        let is_item = name
            .strip_prefix("item-")
            .and_then(|rest| rest.strip_suffix(".json"))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        if !file_metadata.file_type().is_file() || !(is_item || name == "manifest.json") {
            return Err("unknown_content");
        }
        newest = newest.min(age_of(&file_metadata, now).unwrap_or_default());
        if name == "manifest.json" {
            manifest = Some(entry.path());
        }
        files.push(entry.path());
    }
    newest = newest.min(age_of(&metadata, now).unwrap_or_default());
    let manifest = manifest.ok_or("hold_incomplete")?;
    let text = std::fs::read_to_string(&manifest).map_err(|_| "unreadable")?;
    let document: serde_json::Value = serde_json::from_str(&text).map_err(|_| "hold_incomplete")?;
    if document.get("phase").and_then(serde_json::Value::as_str) != Some("complete")
        || document
            .get("schema_version")
            .and_then(serde_json::Value::as_u64)
            != Some(1)
    {
        return Err("hold_incomplete");
    }
    if let Some(repository) = document
        .get("repository")
        .and_then(serde_json::Value::as_str)
    {
        let same = Path::new(repository).canonicalize().ok() == main_root.canonicalize().ok();
        if !same {
            return Err("foreign_repository");
        }
    }
    if newest <= MAINTENANCE_HOLD_RETENTION {
        return Err("hold_recent");
    }
    Ok(files)
}

pub(crate) mod rescue;

#[cfg(test)]
mod tests;
