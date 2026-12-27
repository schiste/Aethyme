//! Bounded trimming of Jujutsu's operation history (`.jj/repo/op_store`).
//!
//! JJ never trims its operation log. Every operation stores a full view, and
//! a view lists every workspace, so in a repository whose broker checkouts
//! are JJ workspaces each operation costs about 1.5 MB: on the busiest
//! repository `op_store/views` reached 35 GB and 23,000 operations in ten
//! days (measured 2026-12-13).
//!
//! The rule keeps the newest [`DEFAULT_KEEP`] operations
//! (`[cleanup] jj_operation_history_keep`, `0` turns it off). Every workspace
//! records the operation its working copy was last updated at
//! (`.jj/working_copy/checkout`, field 2), and JJ loads that operation and
//! walks its ancestors before any command in that workspace, so the rule is
//! built around keeping every workspace loadable. A pass:
//!
//! 1. **Restores** anything a crashed earlier pass left in the quarantine.
//! 2. **Walks** every operation reachable from `op_heads/heads` (protobuf:
//!    field 1 the view id, field 2 the parent ids, field 3 the metadata),
//!    requiring each view file, and **finds the workspaces**: every name in
//!    the head views' working-copy map (view field 8) must have an entry in
//!    `workspace_store/index`, a real directory and a readable `checkout`.
//!    Anything missing or unreadable (an unmounted volume included) ends the
//!    pass before anything changes, as does an indexed workspace that is
//!    present with an unreadable checkout.
//! 3. **Remaps** every workspace whose recorded operation no head reaches to
//!    its rewritten twin (same view and same start, end, description, host
//!    and user metadata), under that working copy's own `working_copy.lock`
//!    with JJ's protocol. This runs on every pass, so a remap that an
//!    earlier pass could not finish (a crash after the abandon) is retried;
//!    a busy working copy is also retried within the pass, a few sweeps
//!    about a minute apart in all.
//! 4. **Abandons**, only when more than twice `keep` operations are
//!    reachable and every workspace is at a reachable operation. First it
//!    moves idle workspaces whose working-copy commit is unchanged forward
//!    to the single head ([`advance`]), so an idle checkout does not pin the
//!    cut. With a
//!    single head, `jj op log` lists the history (no lock held) and the cut
//!    goes at least `keep` deep and below every workspace's operation
//!    (`pinned` when that would abandon fewer than `keep`). The time is
//!    recorded, then, holding the broker's JJ workspace lock only for this:
//!    no working copy may be locked by a JJ command and the heads must still
//!    be the one listed, or nothing is abandoned; then
//!    `jj --ignore-working-copy op abandon ..<cut>` runs. JJ rewrites each
//!    kept operation under a new id; an operation another process committed
//!    on the old history meanwhile shows as a second head
//!    (`concurrent_head`: the pass deletes nothing and the record stays).
//!    Otherwise the workspaces are remapped again.
//! 5. **Deletes**, never within [`MIN_AGE`] of the last recorded abandon
//!    (abandoned files keep their old modification times), the files of
//!    `operations/` and `views/` that nothing protects: everything the heads
//!    reach, and every workspace's operation with all its ancestors. Files
//!    must be at least [`MIN_AGE`] old; at most [`FILES_PER_PASS`] per pass,
//!    each paced. Per small batch: re-walk; per file, pace, re-check its
//!    identity, rename it into `op_store/.aethyme-quarantine/` and check
//!    that what moved is still that file; re-walk again, move back anything
//!    now protected, and only then unlink. A pinned, refused or failed
//!    abandon still deletes what is already unprotected.
//!
//! A workspace that cannot be remapped keeps its whole history and blocks
//! abandoning until a later pass remaps it. The exception is a **stranded**
//! workspace: its recorded operation file is gone (neither in `operations/`
//! nor in the quarantine) and its `checkout` has not changed for
//! [`STRANDED_AFTER`]. JJ cannot load it already (the history it needs was
//! deleted before this rule existed, or by hand), so there is nothing left to
//! protect: it is counted as stranded, not unmapped, and does not block the
//! abandon. Nothing of its history is pinned by it. Repairing or
//! forgetting such a workspace stays a separate, confirmed step. Never `jj util gc`: it runs
//! `git gc --prune=<expiry>`, which can delete objects concurrent agents
//! have just written. Names that are not hex ids (JJ's temporary files) stay.

use crate::ref_backlog::RuleSummary;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

mod activity;
mod advance;
mod advice;
mod bounded_reads;
mod concurrent_head;
mod cut;
mod decode;
mod discovery;
mod estimate;
mod file_replacement;
mod history_abandon;
mod history_remap;
mod history_trim;
mod ids;
mod lane;
mod pass;
mod pass_marker;
mod preparation;
mod protection;
mod protection_walk;
mod quarantine_moves;
mod removal_candidates;
mod settings;
mod store_reads;
mod summary;
#[cfg(test)]
mod tests;
mod unprotected_removal;
mod wire_format;
mod working_copy_lock;
mod workspaces;

pub(crate) use activity::jj_process_running;
use activity::last_operation_at;
#[cfg(test)]
pub(crate) use activity::listing_names_jj;
use activity::working_copy_busy;
pub(crate) use advice::status_advice;
use bounded_reads::read_bounded;
use bounded_reads::read_bounded_by;
use bounded_reads::real_directory;
use bounded_reads::regular_file;
pub(crate) use cut::choose_cut;
pub(crate) use cut::cut_spares;
use decode::checkout_operation;
pub(crate) use decode::decode_operation;
use decode::view_workspace_names;
pub(crate) use discovery::discover_workspaces;
use estimate::abandoned_recently;
use estimate::count_operation_files;
use estimate::estimate_abandon;
use estimate::twins;
use file_replacement::no_follow;
use file_replacement::replace_file;
pub(crate) use history_abandon::abandon_with_jj;
#[cfg(test)]
pub(crate) use history_abandon::guarded_abandon;
#[cfg(test)]
pub(crate) use history_abandon::locked_abandon;
use history_remap::remap_all;
#[cfg(test)]
use history_remap::remap_workspace;
pub(crate) use history_trim::trim;
use ids::hex;
use ids::is_id;
use ids::is_root;
use pass::next_pass_gap;
pub(crate) use pass::run_pass;
use pass_marker::now_ms;
use pass_marker::read_marker;
use pass_marker::write_marker;
use preparation::prepare;
use quarantine_moves::quarantine;
use quarantine_moves::restore_one;
use quarantine_moves::restore_quarantine;
use removal_candidates::candidates;
use removal_candidates::count_deleted;
pub(crate) use settings::keep_setting;
pub(crate) use settings::parse_keep;
use store_reads::read_heads;
use store_reads::read_operation;
use store_reads::store;
use summary::attach_summary;
use unprotected_removal::delete_unprotected;
use wire_format::length_delimited;
use wire_format::unhex;
#[cfg(unix)]
use working_copy_lock::with_working_copy_lock;
#[cfg(not(unix))]
use working_copy_lock::with_working_copy_lock;
use workspaces::read_workspace;
use workspaces::workspace_index;

/// Broker meta key: the earliest epoch-ms the rule runs again.
const DUE_KEY: &str = "jj_op_history.next_due_ms";

/// Broker meta key: the last pass's summary ([`TrimSummary`]).
pub(crate) const SUMMARY_KEY: &str = "jj_op_history.summary";

/// File (under `.aethyme/run/`) recording when the last abandon started.
const ABANDON_MARKER: &str = "jj-op-history-abandoned-at";

/// Quarantine directory inside `op_store` (same file system).
const QUARANTINE: &str = ".aethyme-quarantine";

/// Re-run gap after a pass that found nothing to do or could not decide.
const IDLE_INTERVAL_MS: i64 = 6 * 3_600_000;

/// Re-run gap after a pass that left work behind.
const BUSY_INTERVAL_MS: i64 = 3_600_000;

/// Re-run gap after a pass stopped at a workspace whose directory is gone:
/// the orphan workspace rule, asked to run on the next worker run, forgets
/// such workspaces once it proves them orphaned (its own busy interval is
/// 15 minutes), and the trim retries right after instead of waiting
/// [`IDLE_INTERVAL_MS`] for a moment with no checkout just removed.
const MISSING_WORKSPACE_RETRY_MS: i64 = 15 * 60_000;

/// `[cleanup]` key: operations kept; `0` turns the rule off.
pub(crate) const KEEP_CONFIG_KEY: &str = "jj_operation_history_keep";

/// The default of [`KEEP_CONFIG_KEY`].
pub(crate) const DEFAULT_KEEP: u64 = 1_000;

/// Smallest non-zero [`KEEP_CONFIG_KEY`]: `jj op log` and `jj undo` stay useful.
const MIN_KEEP: i64 = 100;

/// Largest [`KEEP_CONFIG_KEY`].
const MAX_KEEP: i64 = 1_000_000;

/// An unprotected file must be at least this old, and no file is deleted
/// within this long of an abandon.
pub(crate) const MIN_AGE: Duration = Duration::from_secs(2 * 3600);

/// Files one pass deletes at most.
pub(crate) const FILES_PER_PASS: usize = 2_000;

/// Files per quarantine batch.
pub(crate) const RECHECK_EVERY: usize = 64;

/// One pass stops starting deletions after this long.
const PASS_BUDGET: Duration = Duration::from_secs(30);

/// How long the abandon waits for the broker's JJ workspace lock.
const WORKSPACE_LOCK_WAIT: Duration = Duration::from_secs(10);

/// How long a remap waits for one working copy's lock.
const WORKING_COPY_LOCK_WAIT: Duration = Duration::from_secs(2);

/// All remaps of one sweep together.
const REMAP_BUDGET: Duration = Duration::from_secs(20);

/// Sweeps over workspaces whose working copy was busy, within one pass.
const REMAP_ATTEMPTS: u32 = 4;

/// Pause between those sweeps (about a minute in all).
const REMAP_RETRY_GAP: Duration = Duration::from_secs(15);

/// A workspace whose recorded operation file is gone counts as stranded
/// (it no longer blocks the abandon) once its `checkout` is this old: JJ
/// writes an operation before any checkout names it, so a young checkout
/// naming a missing operation may be mid-write or mid-restore.
pub(crate) const STRANDED_AFTER: Duration = Duration::from_secs(24 * 3600);

/// Bound of the `jj op log` listing (run without the broker lock).
const OP_LOG_LIMIT: Duration = Duration::from_secs(60);

/// Bound of the `jj op abandon` (killed: the old heads stay, nothing lost).
/// The broker's JJ workspace lock is held only around it, so this bounds
/// how long a `jj workspace add` can wait behind a trim.
pub(crate) const ABANDON_LIMIT: Duration = Duration::from_secs(90);

/// The abandon runs only when no JJ operation landed for this long: the
/// newest head file and the newest operation file are both older. JJ
/// commits an operation on the head it loaded, so one that lands while the
/// abandon rewrites history forks it; agents' commands come in bursts, and
/// a quiet stretch makes one landing in the next second unlikely.
pub(crate) const ABANDON_QUIET: Duration = Duration::from_secs(120);

/// Bound of the process listing taken right before the abandon.
const PROCESS_LIST_LIMIT: Duration = Duration::from_secs(5);

/// Broker meta key: a `concurrent_head` outcome, kept until the heads are
/// back to one (abandons stay off meanwhile) and shown as status advice.
pub(crate) const CONCURRENT_HEAD_KEY: &str = "jj_op_history.concurrent_head";

/// Status advice for a recorded `concurrent_head`.
pub(crate) const CONCURRENT_HEAD_ADVICE_ID: &str = "cleanup.jj-concurrent-head";

/// How long the advice stays after the heads are back to one.
const CONCURRENT_HEAD_ADVICE_MS: i64 = 7 * 24 * 3_600_000;

/// Largest operation, checkout or workspace-index file read.
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Largest view file read for its workspace map.
const MAX_VIEW_BYTES: u64 = 512 * 1024 * 1024;

/// What one pass saw and did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct TrimSummary {
    pub(crate) at: i64,
    /// `examined` is the unprotected files considered, `removed` the files
    /// deleted (dry: that would be).
    pub(crate) rule: RuleSummary,
    pub(crate) dry_run: bool,
    /// Files in `op_store/operations/` when the pass began.
    pub(crate) operation_files: u64,
    /// Operations reachable from the heads (the root operation excluded).
    pub(crate) reachable_operations: u64,
    /// Workspaces found (named in the head views, or indexed and present).
    pub(crate) workspaces: u64,
    /// `abandoned`, `pinned`, `unmapped_workspace`, `failed`, a refusal
    /// right before JJ ran (`multiple_heads`, `heads_moved`,
    /// `working_copy_busy`, `workspace_lock_busy`), `concurrent_head` (an
    /// operation landed on the old history during the abandon), or
    /// `would_abandon` dry; `None` when no abandon was due.
    pub(crate) abandon: Option<String>,
    /// Operations JJ abandoned (dry: would abandon, pins considered).
    pub(crate) operations_abandoned: u64,
    /// Workspaces moved to their rewritten twin (dry: that would be).
    pub(crate) workspaces_remapped: u64,
    /// Workspaces left at an operation no head reaches.
    pub(crate) workspaces_unmapped: u64,
    /// Workspaces whose recorded operation file is gone and whose checkout
    /// is older than [`STRANDED_AFTER`]: JJ cannot load them, and they do
    /// not block the abandon.
    #[serde(default)]
    pub(crate) workspaces_stranded: u64,
    /// Idle workspaces moved forward to the head before an abandon because
    /// their working-copy commit had not changed (dry: that would be).
    #[serde(default)]
    pub(crate) workspaces_advanced: u64,
    /// Files moved back from the quarantine.
    pub(crate) quarantine_restored: u64,
    pub(crate) operation_files_deleted: u64,
    pub(crate) view_files_deleted: u64,
    pub(crate) bytes_deleted: u64,
    /// How long the broker's JJ workspace lock was held, in milliseconds.
    pub(crate) lock_held_ms: u64,
}

/// Whether a pass changes anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Apply,
    /// Walk and count; remap, abandon and delete nothing.
    DryRun,
}

/// One pass's limits.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Settings {
    pub(crate) keep: u64,
    pub(crate) min_age: Duration,
    pub(crate) cap: usize,
    pub(crate) recheck_every: usize,
    pub(crate) mode: Mode,
    /// Remap sweeps per pass, and the pause between them.
    pub(crate) remap_attempts: u32,
    pub(crate) remap_gap: Duration,
    /// [`STRANDED_AFTER`].
    pub(crate) stranded_after: Duration,
    /// [`advance::ADVANCE_IDLE_AFTER`].
    pub(crate) advance_idle_after: Duration,
    /// The checks right before the abandon.
    pub(crate) guard: Guard,
    /// Off while a recorded `concurrent_head` still has several heads.
    pub(crate) abandon_allowed: bool,
}

/// The checks [`guarded_abandon`] makes besides working copies and heads.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Guard {
    /// No JJ operation may have landed within this long ([`ABANDON_QUIET`]).
    pub(crate) quiet: Duration,
    /// Whether any `jj` process runs; `Err` when that cannot be told.
    pub(crate) jj_running: fn() -> Result<bool, String>,
}

impl Default for Guard {
    fn default() -> Self {
        Self {
            quiet: ABANDON_QUIET,
            jj_running: jj_process_running,
        }
    }
}

/// What the abandon step did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Abandon {
    Abandoned,
    /// A workspace's operation sits so deep that a cut below it would keep
    /// almost everything: nothing was abandoned.
    Pinned,
    /// Refused right before JJ would have run, for the named reason
    /// (another process was active): nothing was abandoned.
    Refused(&'static str),
}

/// Why the protected set could not be established; nothing changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WalkError {
    HeadsUnreadable,
    NoHeads,
    OperationMissing,
    OperationUnreadable,
    ViewMissing,
    ViewUnreadable,
    WorkspacesUnreadable,
    WorkspaceNotIndexed,
    WorkspaceMissing,
    CheckoutUnreadable,
    QuarantineUnreadable,
}

/// The identity `jj op abandon` keeps when it rewrites an operation.
type TwinKey = (String, Vec<Vec<u8>>);

/// Reachable operations by twin key; `None` when two share it.
type Twins = HashMap<TwinKey, Option<String>>;

/// One decoded operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Operation {
    pub(crate) view: Option<String>,
    pub(crate) parents: Vec<String>,
    pub(crate) metadata: Vec<u8>,
}

/// One JJ workspace with a working copy on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Workspace {
    pub(crate) name: String,
    pub(crate) root: PathBuf,
    /// The operation its working copy was last updated at.
    pub(crate) operation: String,
}

/// Operations and views that must stay.
#[derive(Debug, Default)]
pub(crate) struct Protected {
    heads: BTreeSet<String>,
    operations: HashSet<String>,
    views: HashSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    View,
    Operation,
}

/// Drop all but the newest `keep` operations, never one of `pinned` (the
/// operations of `workspaces`), refusing while any of them is busy.
pub(crate) type AbandonHook<'a> =
    dyn FnMut(u64, &BTreeSet<String>, &[Workspace]) -> Result<Abandon, String> + 'a;

/// The seams of one pass.
pub(crate) struct Hooks<'a> {
    pub(crate) abandon: &'a mut AbandonHook<'a>,
    pub(crate) before_unlink: &'a mut dyn FnMut(Option<Instant>) -> bool,
    pub(crate) after_unlink: &'a mut dyn FnMut(u64),
}

/// Where one pass reads and writes.
pub(crate) struct Paths<'a> {
    /// `<root>/.jj/repo`.
    pub(crate) repo: &'a Path,
    /// The abandon marker file.
    pub(crate) marker: &'a Path,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Remap {
    /// Already at a reachable operation.
    Current,
    Moved,
    /// The working copy's lock stayed busy (or could not be taken): tried
    /// again within the pass.
    Busy,
    /// No unique twin, an unreadable file or a link: the workspace keeps
    /// its history (protected), blocks abandoning, and is tried again on
    /// the next pass.
    Unmapped,
}

/// What must not have changed between choosing a file and moving it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Identity {
    inode: (u64, u64),
    modified: Option<SystemTime>,
    len: u64,
}

struct Candidate {
    kind: Kind,
    id: String,
    path: PathBuf,
    bytes: u64,
    identity: Identity,
}

/// A recorded `concurrent_head`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ConcurrentHead {
    pub(crate) at: i64,
    pub(crate) repository: String,
    /// When a later pass found a single head again (abandons resume).
    pub(crate) settled_at: Option<i64>,
}
