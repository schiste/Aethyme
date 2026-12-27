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

use crate::git::GitRepo;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

mod adopted_sessions;
mod attempt_options;
mod attempt_record;
mod branch_advance;
mod branch_move;
mod broker_paths;
mod collisions;
mod config;
mod config_parse;
mod generated_judgement;
mod generated_replacement;
mod interrupted;
mod litter_file_removal;
mod litter_removal;
mod marker_recovery;
mod move_marker;
mod notices;
mod path_overlap;
mod planning;
mod reasons;
pub(crate) mod rescue;
mod state;
mod status_advice;
mod stuck_recovery;
#[cfg(test)]
mod tests;
mod timer;
mod timer_lane;
mod verdicts;

use adopted_sessions::adopted_session_hold;
#[cfg(test)]
pub(crate) use adopted_sessions::adopted_session_in_use;
pub(crate) use adopted_sessions::note_adopted_sessions;
pub(crate) use attempt_options::attempt;
pub(crate) use attempt_record::apply_attempt;
pub(crate) use attempt_record::foreground_attempt;
use attempt_record::record_attempt_telemetry;
pub(crate) use branch_advance::attempt_with;
use branch_move::first_line;
#[cfg(test)]
pub(crate) use branch_move::move_step;
pub(crate) use branch_move::move_step_replacing;
pub(crate) use broker_paths::is_broker_owned_path;
use broker_paths::is_maintenance_hold_name;
use broker_paths::parse_gc_lock_staging_name;
use collisions::filters_apply;
use collisions::ignored_collisions;
pub(crate) use config::load_config;
use config_parse::parse_config;
use generated_judgement::generated_hold_advice;
pub(crate) use generated_judgement::judge_generated;
#[cfg(test)]
use generated_replacement::prune_backups;
pub(crate) use generated_replacement::replace_generated_files;
pub(crate) use generated_replacement::restore_generated_files;
use interrupted::interrupted_advice;
pub(crate) use interrupted::interrupted_commands;
use litter_file_removal::judge_gc_lock_staging;
use litter_file_removal::judge_maintenance_hold;
use litter_removal::add_count;
use litter_removal::age_of;
pub(crate) use litter_removal::sweep_broker_litter;
pub(crate) use marker_recovery::classify_tree;
pub(crate) use marker_recovery::resolve_marker;
use move_marker::clear_marker;
pub(crate) use move_marker::marker_path;
pub(crate) use move_marker::read_marker;
use move_marker::write_marker_new;
pub(crate) use notices::start_reminder;
pub(crate) use notices::stuck_notice;
use path_overlap::ancestors;
use path_overlap::overlapping_paths;
use planning::local_changes;
use planning::overlap_message;
use planning::plan_step;
pub(crate) use state::load_current_state;
pub(crate) use state::load_state;
use state::save_state;
#[cfg(test)]
use status_advice::behind_advice;
use status_advice::human_age;
pub(crate) use status_advice::status_advice;
use stuck_recovery::left_branch_recovery;
use stuck_recovery::state_detached_by_jj;
use stuck_recovery::stuck_recovery_commands;
use stuck_recovery::stuck_verdict;
pub(crate) use timer::claim_timer_slot;
use timer::fetch_backoff_ms;
use timer::take_timer_request;
pub(crate) use timer_lane::run_timer_lane;
use verdicts::behind_verdict;
use verdicts::detached_by_jj;
use verdicts::escalates;
use verdicts::left_its_branch;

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

/// Backups of replaced generated files older than this are removed.
const BACKUP_RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// At most this many backup sets are kept.
const BACKUP_SETS_KEPT: usize = 20;

/// The primary checkout's local changes, read once per attempt.
struct LocalChanges {
    tracked: Vec<String>,
    untracked: Vec<String>,
    /// Outside the broker's own files.
    count: u64,
    broker_paths_ignored: u64,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TreeState {
    /// Every path the move changes is at `to` in the index and on disk.
    AtTo,
    /// Every path the move changes is at `from` in the index and on disk.
    AtFrom,
    /// Neither.
    Partial,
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

/// Sender name of the notes the sync leaves for adopted sessions.
const NOTE_SENDER: &str = "automation:main-checkout-sync";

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

/// The rescue command, as advice prints it.
pub(crate) const RESCUE_COMMAND: &str = "aethyme broker advanced main-checkout rescue";

/// What one litter sweep removed and kept.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LitterSweep {
    pub(crate) swept: u64,
    /// Litter left in place, counted per reason.
    pub(crate) kept_by_reason: BTreeMap<&'static str, u64>,
    /// `.aethyme/`-relative names of what was left, for diagnostics.
    pub(crate) kept: Vec<String>,
}
