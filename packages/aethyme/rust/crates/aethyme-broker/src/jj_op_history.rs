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

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::ref_backlog::RuleSummary;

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

impl TrimSummary {
    fn new(mode: Mode) -> Self {
        Self {
            rule: RuleSummary {
                ran: true,
                ..RuleSummary::default()
            },
            dry_run: mode == Mode::DryRun,
            ..Self::default()
        }
    }

    /// Whether more work may remain, so the next pass comes sooner.
    fn busy(&self) -> bool {
        self.operations_abandoned > 0
            || self.workspaces_unmapped > 0
            || self.rule.removed > 0
            || matches!(
                self.rule.skipped.as_deref(),
                Some("workspace_lock_busy" | "recent_abandon")
            )
            || self.rule.kept_by_reason.contains_key("pass_cap")
            || self.rule.kept_by_reason.contains_key("paced")
            || matches!(
                self.abandon.as_deref(),
                Some(
                    "concurrent_head"
                        | "failed"
                        | "concurrent_head_unresolved"
                        | "repo_busy"
                        | "jj_running"
                        | "process_list_failed"
                        | "multiple_heads"
                        | "heads_moved"
                        | "working_copy_busy"
                        | "workspace_lock_busy"
                )
            )
    }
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

impl Settings {
    pub(crate) fn new(keep: u64, mode: Mode) -> Self {
        Self {
            keep,
            min_age: MIN_AGE,
            cap: FILES_PER_PASS,
            recheck_every: RECHECK_EVERY,
            mode,
            remap_attempts: REMAP_ATTEMPTS,
            remap_gap: REMAP_RETRY_GAP,
            stranded_after: STRANDED_AFTER,
            advance_idle_after: advance::ADVANCE_IDLE_AFTER,
            guard: Guard::default(),
            abandon_allowed: true,
        }
    }

    fn trigger(&self) -> u64 {
        self.keep.saturating_mul(2)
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

impl WalkError {
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::HeadsUnreadable => "operation_heads_unreadable",
            Self::NoHeads => "no_operation_heads",
            Self::OperationMissing => "reachable_operation_missing",
            Self::OperationUnreadable => "operation_unreadable",
            Self::ViewMissing => "reachable_view_missing",
            Self::ViewUnreadable => "head_view_unreadable",
            Self::WorkspacesUnreadable => "workspace_store_unreadable",
            Self::WorkspaceNotIndexed => "workspace_not_indexed",
            Self::WorkspaceMissing => "workspace_missing",
            Self::CheckoutUnreadable => "workspace_checkout_unreadable",
            Self::QuarantineUnreadable => "quarantine_unreadable",
        }
    }
}

/// `[cleanup] jj_operation_history_keep`: absent is [`DEFAULT_KEEP`], `0` is
/// off, otherwise between [`MIN_KEEP`] and [`MAX_KEEP`].
pub(crate) fn parse_keep(value: Option<&toml::Value>) -> Result<u64, String> {
    match value {
        None => Ok(DEFAULT_KEEP),
        Some(toml::Value::Integer(0)) => Ok(0),
        Some(toml::Value::Integer(keep)) if (MIN_KEEP..=MAX_KEEP).contains(keep) => {
            Ok(*keep as u64)
        }
        Some(_) => Err(format!(
            "[cleanup] {KEEP_CONFIG_KEY} must be 0 (off) or a whole number of operations between {MIN_KEEP} and {MAX_KEEP}"
        )),
    }
}

/// [`KEEP_CONFIG_KEY`] of the primary checkout's config. An unreadable or
/// invalid value turns the rule off (the cleanup policy loader reports it):
/// an unattended trim only runs when the setting is known.
pub(crate) fn keep_setting(main_root: &Path) -> u64 {
    (|| -> Result<u64, String> {
        let Some((path, text)) = crate::cleanup_config::cleanup_config_toml(main_root)
            .map_err(|error| error.to_string())?
        else {
            return parse_keep(None);
        };
        let root: toml::Value = toml::from_str(&text)
            .map_err(|error| format!("cannot parse {}: {error}", path.display()))?;
        parse_keep(
            root.get("cleanup")
                .and_then(|cleanup| cleanup.get(KEEP_CONFIG_KEY)),
        )
    })()
    .unwrap_or(0)
}

/// Whether `name` is a JJ object id as the store names its files.
fn is_id(name: &str) -> bool {
    !name.is_empty()
        && name.len().is_multiple_of(2)
        && name
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The root operation's id is all zeros and need not exist on disk.
fn is_root(id: &str) -> bool {
    id.bytes().all(|byte| byte == b'0')
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    text
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}

fn varint(bytes: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *bytes.get(*at)?;
        *at += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

/// The length-delimited fields of a protobuf message, as (field number,
/// value range), skipping fields of every other wire type; `None` when the
/// bytes are not a well-formed message.
fn length_delimited(bytes: &[u8]) -> Option<Vec<(u64, std::ops::Range<usize>)>> {
    let mut fields = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let key = varint(bytes, &mut at)?;
        let (field, wire) = (key >> 3, key & 7);
        match wire {
            0 => {
                varint(bytes, &mut at)?;
            }
            1 => at = at.checked_add(8).filter(|end| *end <= bytes.len())?,
            2 => {
                let len = usize::try_from(varint(bytes, &mut at)?).ok()?;
                let end = at.checked_add(len).filter(|end| *end <= bytes.len())?;
                fields.push((field, at..end));
                at = end;
            }
            5 => at = at.checked_add(4).filter(|end| *end <= bytes.len())?,
            _ => return None,
        }
    }
    Some(fields)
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

impl Operation {
    /// The view and the metadata's start time, end time, description, host
    /// and user (fields 1 to 5, each as encoded), ignoring the rest (tags,
    /// workspace name) whose encoding may vary. `None` when malformed.
    fn twin_key(&self) -> Option<TwinKey> {
        let view = self.view.clone()?;
        let mut parts: Vec<Vec<u8>> = vec![Vec::new(); 5];
        for (field, range) in length_delimited(&self.metadata)? {
            if (1..=5).contains(&field) {
                parts[field as usize - 1] = self.metadata[range].to_vec();
            }
        }
        Some((view, parts))
    }
}

/// An operation file's view id, parent ids (hex) and metadata bytes.
pub(crate) fn decode_operation(bytes: &[u8]) -> Option<Operation> {
    let mut operation = Operation {
        view: None,
        parents: Vec::new(),
        metadata: Vec::new(),
    };
    for (field, range) in length_delimited(bytes)? {
        match field {
            1 => operation.view = Some(hex(&bytes[range])),
            2 => operation.parents.push(hex(&bytes[range])),
            3 => operation.metadata = bytes[range].to_vec(),
            _ => {}
        }
    }
    Some(operation)
}

/// A working copy's recorded operation: field 2 of its `checkout` file, with
/// the byte range it occupies.
fn checkout_operation(bytes: &[u8]) -> Option<(String, std::ops::Range<usize>)> {
    let mut found = None;
    for (field, range) in length_delimited(bytes)? {
        if field == 2 {
            if found.is_some() {
                return None;
            }
            found = Some((hex(&bytes[range.clone()]), range));
        }
    }
    found.filter(|(id, _)| is_id(id))
}

/// The workspace names of a view: the keys of its working-copy map
/// (field 8, entries {1: name, 2: commit id}).
fn view_workspace_names(bytes: &[u8]) -> Option<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for (field, range) in length_delimited(bytes)? {
        if field != 8 {
            continue;
        }
        let entry = &bytes[range];
        for (key, range) in length_delimited(entry)? {
            if key == 1 {
                names.insert(std::str::from_utf8(&entry[range]).ok()?.to_string());
            }
        }
    }
    Some(names)
}

fn read_bounded_by(path: &Path, max: u64) -> Option<Vec<u8>> {
    let metadata = regular_file(path)?;
    if metadata.len() > max {
        return None;
    }
    std::fs::read(path).ok()
}

fn read_bounded(path: &Path) -> Option<Vec<u8>> {
    read_bounded_by(path, MAX_FILE_BYTES)
}

/// A regular file (never a link), or `None`.
fn regular_file(path: &Path) -> Option<std::fs::Metadata> {
    std::fs::symlink_metadata(path)
        .ok()
        .filter(|metadata| metadata.file_type().is_file())
}

fn real_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_dir())
}

fn store(repo: &Path) -> PathBuf {
    repo.join("op_store")
}

fn read_operation(repo: &Path, id: &str) -> Option<Operation> {
    decode_operation(&read_bounded(&store(repo).join("operations").join(id))?)
}

/// One JJ workspace with a working copy on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Workspace {
    pub(crate) name: String,
    pub(crate) root: PathBuf,
    /// The operation its working copy was last updated at.
    pub(crate) operation: String,
}

impl Workspace {
    fn working_copy(root: &Path) -> PathBuf {
        root.join(".jj").join("working_copy")
    }

    fn checkout(&self) -> PathBuf {
        Self::working_copy(&self.root).join("checkout")
    }
}

/// `workspace_store/index`: repeated field 1 of {1: name, 2: path relative
/// to `repo`}. A missing index is empty (JJ creates an empty one for older
/// repositories).
fn workspace_index(repo: &Path) -> Result<Vec<(String, PathBuf)>, WalkError> {
    let path = repo.join("workspace_store").join("index");
    if std::fs::symlink_metadata(&path).is_err() {
        return Ok(Vec::new());
    }
    let bytes = read_bounded(&path).ok_or(WalkError::WorkspacesUnreadable)?;
    let mut indexed = Vec::new();
    for (field, range) in length_delimited(&bytes).ok_or(WalkError::WorkspacesUnreadable)? {
        if field != 1 {
            continue;
        }
        let entry = &bytes[range];
        let (mut name, mut relative) = (None, None);
        for (field, range) in length_delimited(entry).ok_or(WalkError::WorkspacesUnreadable)? {
            let text = std::str::from_utf8(&entry[range])
                .map_err(|_| WalkError::WorkspacesUnreadable)?
                .to_string();
            match field {
                1 => name = Some(text),
                2 => relative = Some(text),
                _ => {}
            }
        }
        let (Some(name), Some(relative)) = (name, relative) else {
            return Err(WalkError::WorkspacesUnreadable);
        };
        indexed.push((name, repo.join(relative)));
    }
    Ok(indexed)
}

/// A workspace's recorded operation, refusing any link on the way.
fn read_workspace(name: &str, root: &Path) -> Result<Workspace, WalkError> {
    let working_copy = Workspace::working_copy(root);
    if !real_directory(&root.join(".jj")) || !real_directory(&working_copy) {
        return Err(WalkError::WorkspaceMissing);
    }
    let operation = read_bounded(&working_copy.join("checkout"))
        .as_deref()
        .and_then(checkout_operation)
        .map(|(id, _)| id)
        .ok_or(WalkError::CheckoutUnreadable)?;
    Ok(Workspace {
        name: name.to_string(),
        root: root.to_path_buf(),
        operation,
    })
}

/// Every workspace JJ knows: each name in a head view's working-copy map
/// must be indexed, present and readable (otherwise the pass stops: a
/// workspace on an unmounted volume is never dropped). Indexed workspaces
/// the views no longer name are added when present; one whose directory is
/// gone is a stale index entry (JJ keeps the entries of forgotten
/// workspaces), but one present with an unreadable checkout stops the pass.
pub(crate) fn discover_workspaces(
    repo: &Path,
    heads: &BTreeSet<String>,
) -> Result<Vec<Workspace>, WalkError> {
    let mut named = BTreeSet::new();
    for head in heads {
        if is_root(head) {
            continue;
        }
        let view = read_operation(repo, head)
            .and_then(|operation| operation.view)
            .ok_or(WalkError::OperationUnreadable)?;
        let bytes = read_bounded_by(&store(repo).join("views").join(view), MAX_VIEW_BYTES)
            .ok_or(WalkError::ViewUnreadable)?;
        named.extend(view_workspace_names(&bytes).ok_or(WalkError::ViewUnreadable)?);
    }
    let indexed = workspace_index(repo)?;
    let mut workspaces = Vec::new();
    for name in &named {
        let (_, root) = indexed
            .iter()
            .find(|(known, _)| known == name)
            .ok_or(WalkError::WorkspaceNotIndexed)?;
        workspaces.push(read_workspace(name, root)?);
    }
    for (name, root) in &indexed {
        if named.contains(name) {
            continue;
        }
        match read_workspace(name, root) {
            Ok(workspace) => workspaces.push(workspace),
            Err(WalkError::WorkspaceMissing) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(workspaces)
}

fn read_heads(repo: &Path) -> Result<BTreeSet<String>, WalkError> {
    let entries = std::fs::read_dir(repo.join("op_heads").join("heads"))
        .map_err(|_| WalkError::HeadsUnreadable)?;
    let mut heads = BTreeSet::new();
    for entry in entries {
        let name = entry.map_err(|_| WalkError::HeadsUnreadable)?.file_name();
        if let Some(name) = name.to_str().filter(|name| is_id(name)) {
            heads.insert(name.to_string());
        }
    }
    if heads.is_empty() {
        return Err(WalkError::NoHeads);
    }
    Ok(heads)
}

/// Operations and views that must stay.
#[derive(Debug, Default)]
pub(crate) struct Protected {
    heads: BTreeSet<String>,
    operations: HashSet<String>,
    views: HashSet<String>,
}

impl Protected {
    /// Everything reachable from the heads; any missing or unreadable
    /// operation or view is an error.
    pub(crate) fn from_heads(repo: &Path) -> Result<Self, WalkError> {
        let mut protected = Self::default();
        protected.extend_from_heads(repo)?;
        Ok(protected)
    }

    fn extend_from_heads(&mut self, repo: &Path) -> Result<(), WalkError> {
        let heads = read_heads(repo)?;
        self.extend(repo, heads.iter().cloned().collect(), true)?;
        self.heads = heads;
        Ok(())
    }

    /// Also each workspace's operation with every ancestor that still
    /// exists: what JJ loads before a command in that workspace.
    fn extend_from_workspaces(
        &mut self,
        repo: &Path,
        workspaces: &[Workspace],
    ) -> Result<(), WalkError> {
        for workspace in workspaces {
            self.extend(repo, vec![workspace.operation.clone()], false)?;
        }
        Ok(())
    }

    /// Heads and workspaces, re-read.
    fn refresh(&mut self, repo: &Path) -> Result<(), WalkError> {
        self.extend_from_heads(repo)?;
        let workspaces = discover_workspaces(repo, &self.heads)?;
        self.extend_from_workspaces(repo, &workspaces)
    }

    /// Walk from `starts`. A present operation that cannot be read is an
    /// error either way. `strict`: a missing operation or view is an error
    /// too; otherwise the walk stops where history is already gone.
    fn extend(&mut self, repo: &Path, starts: Vec<String>, strict: bool) -> Result<(), WalkError> {
        let views = store(repo).join("views");
        let mut stack = starts;
        while let Some(id) = stack.pop() {
            if self.operations.contains(&id) {
                continue;
            }
            let path = store(repo).join("operations").join(&id);
            if std::fs::symlink_metadata(&path).is_err() {
                if is_root(&id) {
                    self.operations.insert(id);
                    continue;
                }
                if strict {
                    return Err(WalkError::OperationMissing);
                }
                continue;
            }
            let operation = read_operation(repo, &id)
                .filter(|operation| operation.view.as_deref().is_some_and(is_id))
                .ok_or(WalkError::OperationUnreadable)?;
            let view = operation.view.unwrap_or_default();
            if strict && regular_file(&views.join(&view)).is_none() {
                return Err(WalkError::ViewMissing);
            }
            self.views.insert(view);
            self.operations.insert(id);
            stack.extend(operation.parents.into_iter().filter(|parent| is_id(parent)));
        }
        Ok(())
    }

    /// Protected operations that have a file (the root's need not).
    pub(crate) fn operation_count(&self) -> u64 {
        self.operations.iter().filter(|id| !is_root(id)).count() as u64
    }

    fn holds(&self, kind: Kind, id: &str) -> bool {
        match kind {
            Kind::View => self.views.contains(id),
            Kind::Operation => self.operations.contains(id),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    View,
    Operation,
}

impl Kind {
    fn directory(self) -> &'static str {
        match self {
            Self::View => "views",
            Self::Operation => "operations",
        }
    }
}

/// Count the id-named entries of `op_store/operations`.
fn count_operation_files(repo: &Path) -> Option<u64> {
    let entries = std::fs::read_dir(store(repo).join("operations")).ok()?;
    let mut count = 0;
    for entry in entries {
        if entry.ok()?.file_name().to_str().is_some_and(is_id) {
            count += 1;
        }
    }
    Some(count)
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

fn now_ms(now: SystemTime) -> u64 {
    now.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// When the last abandon started; `Err` when the marker exists but cannot
/// be read (treated as recent).
fn read_marker(marker: &Path) -> Result<Option<u64>, ()> {
    if std::fs::symlink_metadata(marker).is_err() {
        return Ok(None);
    }
    read_bounded(marker)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|text| text.trim().parse().ok())
        .map(Some)
        .ok_or(())
}

fn write_marker(marker: &Path, now: SystemTime) -> std::io::Result<()> {
    if let Some(parent) = marker.parent() {
        std::fs::create_dir_all(parent)?;
    }
    replace_file(marker, now_ms(now).to_string().as_bytes())
}

/// One pass. Only `hooks.abandon` takes the broker's JJ workspace lock.
pub(crate) fn trim(
    paths: &Paths<'_>,
    settings: &Settings,
    now: SystemTime,
    deadline: Instant,
    hooks: &mut Hooks<'_>,
) -> TrimSummary {
    let mut summary = TrimSummary::new(settings.mode);
    let prepared = prepare(paths, settings, now, hooks, &mut summary);
    let Some((mut protected, workspaces)) = prepared else {
        return summary;
    };
    if summary.operation_files <= settings.trigger()
        || summary.abandon.as_deref() == Some("abandoned")
    {
        return summary;
    }
    match read_marker(paths.marker) {
        Ok(Some(at)) if now_ms(now).saturating_sub(at) < settings.min_age.as_millis() as u64 => {
            summary.rule.skip("recent_abandon");
            return summary;
        }
        Ok(_) => {}
        Err(()) => {
            summary.rule.skip("abandon_marker_unreadable");
            return summary;
        }
    }
    if let Err(error) = protected.extend_from_workspaces(paths.repo, &workspaces) {
        summary.rule.skip(error.reason());
        return summary;
    }
    let _span = crate::phase_telemetry::span("jj_op_history_delete");
    delete_unprotected(
        paths.repo,
        &mut protected,
        settings,
        now,
        deadline,
        hooks,
        &mut summary,
    );
    summary
}

/// Restore, walk, remap and (when due) abandon. `None` when the pass must
/// stop.
fn prepare(
    paths: &Paths<'_>,
    settings: &Settings,
    now: SystemTime,
    hooks: &mut Hooks<'_>,
    summary: &mut TrimSummary,
) -> Option<(Protected, Vec<Workspace>)> {
    let repo = paths.repo;
    if settings.mode == Mode::Apply {
        let _span = crate::phase_telemetry::span("jj_op_history_quarantine_restore");
        match restore_quarantine(repo) {
            Ok(restored) => summary.quarantine_restored = restored,
            Err(error) => {
                summary.rule.skip(error.reason());
                return None;
            }
        }
    }
    let count = {
        let _span = crate::phase_telemetry::span("jj_op_history_count");
        count_operation_files(repo)
    };
    let Some(count) = count else {
        summary.rule.skip("operations_unreadable");
        return None;
    };
    summary.operation_files = count;
    let walked = {
        let _span = crate::phase_telemetry::span("jj_op_history_walk");
        Protected::from_heads(repo).and_then(|reachable| {
            let workspaces = discover_workspaces(repo, &reachable.heads)?;
            Ok((reachable, workspaces))
        })
    };
    let (reachable, mut workspaces) = match walked {
        Ok(walked) => walked,
        Err(error) => {
            summary.rule.skip(error.reason());
            return None;
        }
    };
    summary.workspaces = workspaces.len() as u64;
    summary.reachable_operations = reachable.operation_count();
    // Several heads soon after an abandon: an operation may have landed on
    // the old history after the last look (JJ merges the heads on its next
    // command). Report it as a concurrent head, not ordinary divergence.
    if reachable.heads.len() > 1 && abandoned_recently(paths.marker, now, settings.min_age) {
        summary.abandon = Some("concurrent_head".into());
        return None;
    }
    // Every pass: a remap an earlier pass could not finish is retried.
    remap_all(repo, &mut workspaces, &reachable, settings, now, summary);
    if summary.reachable_operations <= settings.trigger() {
        return Some((reachable, workspaces));
    }
    if summary.workspaces_unmapped > 0 {
        summary.abandon = Some("unmapped_workspace".into());
        return Some((reachable, workspaces));
    }
    if !settings.abandon_allowed {
        summary.abandon = Some("concurrent_head_unresolved".into());
        return Some((reachable, workspaces));
    }
    advance::advance_all(repo, &mut workspaces, &reachable, settings, now, summary);
    let pinned: BTreeSet<String> = workspaces
        .iter()
        .map(|workspace| workspace.operation.clone())
        .collect();
    if settings.mode == Mode::DryRun {
        let (abandoned, outcome) = estimate_abandon(repo, &reachable, settings.keep, &pinned);
        summary.operations_abandoned = abandoned;
        summary.abandon = Some(outcome.into());
        return Some((reachable, workspaces));
    }
    // Recorded before JJ runs: files it orphans keep their old times.
    let previous = read_bounded(paths.marker);
    if write_marker(paths.marker, now).is_err() {
        summary.abandon = Some("failed".into());
        return Some((reachable, workspaces));
    }
    let abandoned = {
        let _span = crate::phase_telemetry::span("jj_op_history_abandon");
        (hooks.abandon)(settings.keep, &pinned, &workspaces)
    };
    let not_abandoned = match abandoned {
        Ok(Abandon::Abandoned) => None,
        Ok(Abandon::Pinned) => Some("pinned"),
        Ok(Abandon::Refused(reason)) => Some(reason),
        Err(error) => {
            summary.abandon = Some("failed".into());
            crate::warn_unrecorded("trim the JJ operation history", Err::<(), _>(error));
            // Killed or failing after JJ already moved the heads, the
            // abandon may have applied: remap as after a success. The
            // record stays either way.
            if read_heads(repo).ok().as_ref() == Some(&reachable.heads) {
                return Some((reachable, workspaces));
            }
            None
        }
    };
    if let Some(outcome) = not_abandoned {
        // Nothing was abandoned: the earlier record stands.
        let restored = match &previous {
            Some(bytes) => replace_file(paths.marker, bytes),
            None => std::fs::remove_file(paths.marker),
        };
        crate::warn_unrecorded("restore the JJ abandon record", restored);
        summary.abandon = Some(outcome.into());
        return Some((reachable, workspaces));
    }
    if summary.abandon.is_none() {
        summary.abandon = Some("abandoned".into());
    }
    // An operation another process committed on the old history while JJ
    // rewrote it is a second head whose only common ancestor with the new
    // one may be the root: JJ merges them on its next command. Leave the
    // record (the next passes wait) and delete nothing now.
    if !matches!(read_heads(repo), Ok(heads) if heads.len() == 1) {
        summary.abandon = Some("concurrent_head".into());
        return None;
    }
    let rewalked = {
        let _span = crate::phase_telemetry::span("jj_op_history_walk");
        Protected::from_heads(repo)
    };
    let after = match rewalked {
        Ok(after) => after,
        Err(error) => {
            summary.rule.skip(error.reason());
            return None;
        }
    };
    let before = summary.reachable_operations;
    summary.reachable_operations = after.operation_count();
    summary.operations_abandoned = before.saturating_sub(summary.reachable_operations);
    remap_all(repo, &mut workspaces, &after, settings, now, summary);
    // Once more: an operation that landed after the first look.
    #[cfg(test)]
    tests::before_late_heads_check();
    if !matches!(read_heads(repo), Ok(heads) if heads.len() == 1) {
        summary.abandon = Some("concurrent_head".into());
        return None;
    }
    Some((after, workspaces))
}

/// Whether the abandon record is younger than `window` (an unreadable one
/// counts as recent).
fn abandoned_recently(marker: &Path, now: SystemTime, window: Duration) -> bool {
    match read_marker(marker) {
        Ok(Some(at)) => now_ms(now).saturating_sub(at) < window.as_millis() as u64,
        Ok(None) => false,
        Err(()) => true,
    }
}

/// The dry-run estimate of the abandon, pins considered: distance from the
/// heads stands in for `jj op log`'s order.
fn estimate_abandon(
    repo: &Path,
    reachable: &Protected,
    keep: u64,
    pinned: &BTreeSet<String>,
) -> (u64, &'static str) {
    let mut depth: HashMap<String, usize> = HashMap::new();
    let mut queue: VecDeque<(String, usize)> = reachable
        .heads
        .iter()
        .map(|head| (head.clone(), 0))
        .collect();
    while let Some((id, at)) = queue.pop_front() {
        if is_root(&id) || depth.contains_key(&id) {
            continue;
        }
        depth.insert(id.clone(), at);
        if let Some(operation) = read_operation(repo, &id) {
            queue.extend(operation.parents.into_iter().map(|parent| (parent, at + 1)));
        }
    }
    let keep = usize::try_from(keep).unwrap_or(usize::MAX);
    let deepest_pin = pinned
        .iter()
        .filter_map(|id| depth.get(id))
        .max()
        .map_or(0, |at| at + 1);
    let cut = keep.max(deepest_pin);
    let abandoned = depth.values().filter(|at| **at >= cut).count();
    if abandoned < keep.max(1) {
        (0, "pinned")
    } else {
        (abandoned as u64, "would_abandon")
    }
}

/// Each reachable operation by [`Operation::twin_key`].
fn twins(repo: &Path, reachable: &Protected) -> Twins {
    let mut twins = Twins::new();
    for id in &reachable.operations {
        let Some(key) = read_operation(repo, id).and_then(|operation| operation.twin_key()) else {
            continue;
        };
        twins
            .entry(key)
            .and_modify(|twin| *twin = None)
            .or_insert_with(|| Some(id.clone()));
    }
    twins
}

/// Move every workspace whose recorded operation no head reaches to its
/// rewritten twin; dry: count those that would move. A workspace whose
/// working copy was busy is tried again, up to `settings.remap_attempts`
/// sweeps `settings.remap_gap` apart, so a remap right after an abandon
/// does not leave it unloadable until the next pass.
fn remap_all(
    repo: &Path,
    workspaces: &mut [Workspace],
    reachable: &Protected,
    settings: &Settings,
    now: SystemTime,
    summary: &mut TrimSummary,
) {
    summary.workspaces_remapped = 0;
    summary.workspaces_unmapped = 0;
    summary.workspaces_stranded = 0;
    let mut pending: Vec<usize> = (0..workspaces.len())
        .filter(|at| !reachable.operations.contains(&workspaces[*at].operation))
        .collect();
    // Stranded: the operation file is gone (not merely quarantined) and the
    // checkout is old. Nothing of its history is left to keep, and a remap
    // could never find its twin.
    pending.retain(|at| {
        let workspace = &workspaces[*at];
        let gone = |path: PathBuf| {
            matches!(std::fs::symlink_metadata(path),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        };
        let stranded = !is_root(&workspace.operation)
            && gone(store(repo).join("operations").join(&workspace.operation))
            && gone(quarantine(repo, Kind::Operation).join(&workspace.operation))
            && regular_file(&workspace.checkout())
                .and_then(|metadata| metadata.modified().ok())
                .is_some_and(|modified| {
                    now.duration_since(modified)
                        .is_ok_and(|age| age >= settings.stranded_after)
                });
        if stranded {
            summary.workspaces_stranded += 1;
        }
        !stranded
    });
    if pending.is_empty() {
        return;
    }
    let _span = crate::phase_telemetry::span("jj_op_history_remap");
    let twins = twins(repo, reachable);
    let mut unmapped = 0;
    for attempt in 0..settings.remap_attempts.max(1) {
        if attempt > 0 {
            std::thread::sleep(settings.remap_gap);
        }
        let deadline = Instant::now() + REMAP_BUDGET;
        let mut busy = Vec::new();
        for at in pending {
            let workspace = &mut workspaces[at];
            let moved = match settings.mode {
                Mode::DryRun => {
                    let twin = read_operation(repo, &workspace.operation)
                        .and_then(|operation| operation.twin_key())
                        .and_then(|key| twins.get(&key).cloned().flatten());
                    if twin.is_some() {
                        Remap::Moved
                    } else {
                        Remap::Unmapped
                    }
                }
                Mode::Apply => remap_workspace(repo, workspace, reachable, &twins, deadline),
            };
            match moved {
                Remap::Current => {}
                Remap::Moved => {
                    summary.workspaces_remapped += 1;
                    if settings.mode == Mode::Apply
                        && let Some((twin, _)) = read_bounded(&workspace.checkout())
                            .as_deref()
                            .and_then(checkout_operation)
                    {
                        workspace.operation = twin;
                    }
                }
                Remap::Busy => busy.push(at),
                Remap::Unmapped => unmapped += 1,
            }
        }
        pending = busy;
        if pending.is_empty() {
            break;
        }
        crate::phase_telemetry::add("jj_op_history_remap_busy_retry", Duration::ZERO);
    }
    summary.workspaces_unmapped = unmapped + pending.len() as u64;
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

fn remap_workspace(
    repo: &Path,
    workspace: &Workspace,
    reachable: &Protected,
    twins: &Twins,
    deadline: Instant,
) -> Remap {
    // Only real directories: a linked `.jj` or `working_copy` could point
    // the rewrite (or the lock file) at another repository's files.
    let working_copy = Workspace::working_copy(&workspace.root);
    if !real_directory(&workspace.root.join(".jj")) || !real_directory(&working_copy) {
        return Remap::Unmapped;
    }
    let wait = WORKING_COPY_LOCK_WAIT.min(deadline.saturating_duration_since(Instant::now()));
    let lock_path = working_copy.join("working_copy.lock");
    with_working_copy_lock(&lock_path, wait, || {
        let path = workspace.checkout();
        // `read_bounded` refuses a linked `checkout`.
        let Some(bytes) = read_bounded(&path) else {
            return Remap::Unmapped;
        };
        let Some((old, range)) = checkout_operation(&bytes) else {
            return Remap::Unmapped;
        };
        if reachable.operations.contains(&old) {
            return Remap::Current;
        }
        let Some(key) = read_operation(repo, &old).and_then(|operation| operation.twin_key())
        else {
            return Remap::Unmapped;
        };
        let Some(Some(twin)) = twins.get(&key) else {
            return Remap::Unmapped;
        };
        let Some(twin_bytes) = unhex(twin).filter(|twin| twin.len() == range.len()) else {
            return Remap::Unmapped;
        };
        let mut rewritten = bytes.clone();
        rewritten[range].copy_from_slice(&twin_bytes);
        if replace_file(&path, &rewritten).is_err() {
            return Remap::Unmapped;
        }
        Remap::Moved
    })
    .unwrap_or(Remap::Busy)
}

/// Options that never follow a link at the final path component.
fn no_follow(options: &mut std::fs::OpenOptions) -> &mut std::fs::OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options
}

/// Replace `path` with `bytes` atomically: a fresh, uniquely named sibling
/// (created exclusively, never through a link), synced, renamed over it,
/// and the directory synced.
fn replace_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;

    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let name = path.file_name().map_or_else(
        || "file".to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let temporary = path.with_file_name(format!(
        ".{name}.aethyme-replace.{}.{nanos}.tmp",
        std::process::id()
    ));
    let mut file =
        no_follow(std::fs::OpenOptions::new().write(true).create_new(true)).open(&temporary)?;
    let written = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        crate::warn_unrecorded(
            "remove a partly written JJ operation file",
            std::fs::remove_file(&temporary),
        );
        return written;
    }
    sync_parent(path);
    Ok(())
}

/// Best effort: make a rename in `path`'s directory durable.
#[cfg_attr(not(unix), allow(unused_variables))]
fn sync_parent(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent()
        && let Ok(directory) = std::fs::File::open(parent)
    {
        crate::warn_unrecorded("sync a JJ operation store directory", directory.sync_all());
    }
}

/// Run `body` holding a JJ working copy's lock file the way JJ does on Unix:
/// `flock` the file, confirm the path still names the locked file, and
/// unlink it before unlocking. `None` when it stays busy for `wait`, or the
/// name is a link.
#[cfg(unix)]
fn with_working_copy_lock<T>(path: &Path, wait: Duration, body: impl FnOnce() -> T) -> Option<T> {
    use std::os::unix::fs::MetadataExt as _;

    let deadline = Instant::now() + wait;
    loop {
        let file = no_follow(
            std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true),
        )
        .open(path)
        .ok()?;
        match file.try_lock() {
            Ok(()) => {
                let same = file
                    .metadata()
                    .ok()
                    .zip(std::fs::symlink_metadata(path).ok())
                    .is_some_and(|(held, named)| {
                        held.ino() == named.ino() && held.dev() == named.dev()
                    });
                if same {
                    let result = body();
                    crate::warn_unrecorded(
                        "remove a released JJ working-copy lock file",
                        std::fs::remove_file(path),
                    );
                    drop(file);
                    return Some(result);
                }
            }
            Err(std::fs::TryLockError::WouldBlock) => {}
            Err(std::fs::TryLockError::Error(_)) => return None,
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(not(unix))]
fn with_working_copy_lock<T>(_: &Path, _: Duration, _: impl FnOnce() -> T) -> Option<T> {
    None
}

fn quarantine(repo: &Path, kind: Kind) -> PathBuf {
    store(repo).join(QUARANTINE).join(kind.directory())
}

/// Move a quarantined file back; when JJ has written the same
/// (content-addressed) file again meanwhile, drop the quarantined copy.
fn restore_one(repo: &Path, kind: Kind, id: &str) -> std::io::Result<()> {
    let held = quarantine(repo, kind).join(id);
    let home = store(repo).join(kind.directory()).join(id);
    if std::fs::symlink_metadata(&home).is_ok() {
        return std::fs::remove_file(&held);
    }
    std::fs::rename(&held, &home)
}

/// Move back everything a crashed pass left in the quarantine.
fn restore_quarantine(repo: &Path) -> Result<u64, WalkError> {
    let mut restored = 0;
    for kind in [Kind::View, Kind::Operation] {
        let entries = match std::fs::read_dir(quarantine(repo, kind)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(WalkError::QuarantineUnreadable),
        };
        for entry in entries {
            let name = entry
                .map_err(|_| WalkError::QuarantineUnreadable)?
                .file_name();
            let Some(id) = name.to_str().filter(|name| is_id(name)) else {
                continue;
            };
            restore_one(repo, kind, id).map_err(|_| WalkError::QuarantineUnreadable)?;
            restored += 1;
        }
    }
    Ok(restored)
}

/// What must not have changed between choosing a file and moving it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Identity {
    inode: (u64, u64),
    modified: Option<SystemTime>,
    len: u64,
}

impl Identity {
    fn of(metadata: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        let inode = {
            use std::os::unix::fs::MetadataExt as _;
            (metadata.dev(), metadata.ino())
        };
        #[cfg(not(unix))]
        let inode = (0, 0);
        Self {
            inode,
            modified: metadata.modified().ok(),
            len: metadata.len(),
        }
    }
}

struct Candidate {
    kind: Kind,
    id: String,
    path: PathBuf,
    bytes: u64,
    identity: Identity,
}

fn candidates(
    repo: &Path,
    protected: &Protected,
    settings: &Settings,
    now: SystemTime,
    summary: &mut TrimSummary,
) -> Option<Vec<Candidate>> {
    let mut found = Vec::new();
    for kind in [Kind::View, Kind::Operation] {
        let Ok(entries) = std::fs::read_dir(store(repo).join(kind.directory())) else {
            summary.rule.skip("store_directory_unreadable");
            return None;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                summary.rule.keep("entry_unreadable");
                continue;
            };
            let name = entry.file_name();
            let Some(id) = name.to_str().filter(|name| is_id(name)) else {
                summary.rule.keep("foreign_entry");
                continue;
            };
            if protected.holds(kind, id) {
                continue;
            }
            summary.rule.examined += 1;
            let path = entry.path();
            let Some(metadata) = regular_file(&path) else {
                summary.rule.keep("not_a_regular_file");
                continue;
            };
            let Ok(modified) = metadata.modified() else {
                summary.rule.keep("age_unknown");
                continue;
            };
            // A modification time in the future counts as young.
            if !now
                .duration_since(modified)
                .is_ok_and(|age| age >= settings.min_age)
            {
                summary.rule.keep("too_young");
                continue;
            }
            found.push(Candidate {
                kind,
                id: id.to_string(),
                path,
                bytes: metadata.len(),
                identity: Identity::of(&metadata),
            });
        }
    }
    // Views first: they hold the bytes.
    found.sort_by(|left, right| (left.kind, &left.id).cmp(&(right.kind, &right.id)));
    Some(found)
}

fn count_deleted(summary: &mut TrimSummary, candidate: &Candidate) {
    summary.rule.removed += 1;
    summary.bytes_deleted += candidate.bytes;
    match candidate.kind {
        Kind::View => summary.view_files_deleted += 1,
        Kind::Operation => summary.operation_files_deleted += 1,
    }
}

fn delete_unprotected(
    repo: &Path,
    protected: &mut Protected,
    settings: &Settings,
    now: SystemTime,
    deadline: Instant,
    hooks: &mut Hooks<'_>,
    summary: &mut TrimSummary,
) {
    let Some(found) = candidates(repo, protected, settings, now, summary) else {
        return;
    };
    if settings.mode == Mode::Apply && !found.is_empty() {
        for kind in [Kind::View, Kind::Operation] {
            if std::fs::create_dir_all(quarantine(repo, kind)).is_err() {
                summary.rule.skip("quarantine_unwritable");
                return;
            }
        }
    }
    let batch_size = settings.recheck_every.max(1);
    for (batch_index, batch) in found.chunks(batch_size).enumerate() {
        if let Err(error) = protected.refresh(repo) {
            // Stop: an operation or workspace could not be followed.
            summary.rule.skip(error.reason());
            for _ in batch_index * batch_size..found.len() {
                summary.rule.keep("walk_failed");
            }
            return;
        }
        let mut moved: Vec<&Candidate> = Vec::new();
        for candidate in batch {
            if protected.holds(candidate.kind, &candidate.id) {
                summary.rule.keep("protected_now");
                continue;
            }
            if summary.rule.removed as usize + moved.len() >= settings.cap
                || Instant::now() >= deadline
            {
                summary.rule.keep("pass_cap");
                continue;
            }
            // Pace first: the pacer may wait, and the identity check below
            // must be the last look before the move.
            if settings.mode == Mode::Apply && !(hooks.before_unlink)(Some(deadline)) {
                summary.rule.keep("paced");
                continue;
            }
            if !regular_file(&candidate.path)
                .is_some_and(|metadata| Identity::of(&metadata) == candidate.identity)
            {
                summary.rule.keep("changed");
                continue;
            }
            if settings.mode == Mode::DryRun {
                count_deleted(summary, candidate);
                continue;
            }
            #[cfg(test)]
            tests::before_move(&candidate.path);
            let held = quarantine(repo, candidate.kind).join(&candidate.id);
            match std::fs::rename(&candidate.path, &held) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    summary.rule.keep("remove_failed");
                    continue;
                }
            }
            // JJ may have rewritten the (content-addressed) file between the
            // check and the move: what moved must be what was chosen.
            if !regular_file(&held)
                .is_some_and(|metadata| Identity::of(&metadata) == candidate.identity)
            {
                if restore_one(repo, candidate.kind, &candidate.id).is_ok() {
                    summary.quarantine_restored += 1;
                }
                summary.rule.keep("changed");
                continue;
            }
            moved.push(candidate);
        }
        if moved.is_empty() {
            continue;
        }
        // Re-walk with the batch out of place: anything something now
        // reaches goes back before any unlink.
        if let Err(error) = protected.refresh(repo) {
            summary.rule.skip(error.reason());
            for candidate in &moved {
                if restore_one(repo, candidate.kind, &candidate.id).is_ok() {
                    summary.quarantine_restored += 1;
                }
            }
            return;
        }
        for candidate in moved {
            if protected.holds(candidate.kind, &candidate.id) {
                if restore_one(repo, candidate.kind, &candidate.id).is_ok() {
                    summary.quarantine_restored += 1;
                }
                summary.rule.keep("restored");
                continue;
            }
            match std::fs::remove_file(quarantine(repo, candidate.kind).join(&candidate.id)) {
                Ok(()) => {
                    (hooks.after_unlink)(candidate.bytes);
                    count_deleted(summary, candidate);
                }
                Err(_) => summary.rule.keep("remove_failed"),
            }
        }
    }
}

/// Where the cut goes in `ids` (newest first): at least `keep` deep and
/// below every pinned operation. `None` when that would abandon fewer than
/// `keep`.
pub(crate) fn choose_cut(ids: &[&str], keep: u64, pinned: &BTreeSet<String>) -> Option<usize> {
    let keep = usize::try_from(keep).unwrap_or(usize::MAX);
    let deepest_pin = ids
        .iter()
        .rposition(|id| pinned.contains(*id))
        .map_or(0, |position| position + 1);
    let cut = keep.max(deepest_pin);
    (ids.len().saturating_sub(cut) >= keep.max(1)).then_some(cut)
}

/// Whether `..cutoff` (the cutoff and all its ancestors) spares every
/// pinned operation. Merged histories make list order alone insufficient.
pub(crate) fn cut_spares(
    repo: &Path,
    cutoff: &str,
    pinned: &BTreeSet<String>,
) -> Result<bool, WalkError> {
    let mut doomed = Protected::default();
    doomed.extend(repo, vec![cutoff.to_string()], true)?;
    Ok(!pinned.iter().any(|id| doomed.operations.contains(id)))
}

/// Whether a working copy's lock is held right now (one non-blocking try,
/// with JJ's protocol); a link or an unusable directory counts as busy.
fn working_copy_busy(workspace: &Workspace) -> bool {
    let working_copy = Workspace::working_copy(&workspace.root);
    if !real_directory(&workspace.root.join(".jj")) || !real_directory(&working_copy) {
        return true;
    }
    with_working_copy_lock(
        &working_copy.join("working_copy.lock"),
        Duration::ZERO,
        || (),
    )
    .is_none()
}

/// When the newest JJ operation landed: the latest modification time of
/// the head files and of the operation files. `None` when unreadable.
fn last_operation_at(repo: &Path) -> Option<SystemTime> {
    let mut newest = SystemTime::UNIX_EPOCH;
    for directory in [
        repo.join("op_heads").join("heads"),
        store(repo).join("operations"),
    ] {
        for entry in std::fs::read_dir(directory).ok()? {
            let entry = entry.ok()?;
            if !entry.file_name().to_str().is_some_and(is_id) {
                continue;
            }
            newest = newest.max(entry.metadata().ok()?.modified().ok()?);
        }
    }
    Some(newest)
}

/// Whether a `ps` listing (one command name per line, possibly a path)
/// names a `jj` process.
pub(crate) fn listing_names_jj(listing: &str) -> bool {
    listing.lines().any(|line| {
        let command = line.trim();
        Path::new(command)
            .file_name()
            .and_then(|name| name.to_str())
            == Some("jj")
    })
}

/// Whether any `jj` process runs on this host: `ps -A -o comm=` (no extra
/// permissions on macOS or Linux). Which repository a process works on is
/// not reliably visible, so any `jj` counts.
pub(crate) fn jj_process_running() -> Result<bool, String> {
    let _span = crate::phase_telemetry::span("jj_op_history_process_check");
    let mut command = std::process::Command::new(crate::system_programs::ps());
    command.args(["-A", "-o", "comm="]);
    let output = crate::bounded_output::output_within(&mut command, PROCESS_LIST_LIMIT)
        .map_err(|error| format!("could not list processes: {error}"))?
        .ok_or_else(|| "the process listing timed out".to_string())?;
    if !output.status.success() {
        return Err(format!("ps failed: {}", output.status));
    }
    Ok(listing_names_jj(&String::from_utf8_lossy(&output.stdout)))
}

/// The last checks before `run` abandons, done while the caller holds the
/// broker's JJ workspace lock. JJ commits an operation on the head it
/// loaded, so one committed on the old history during the rewrite forks
/// it; each check refuses (nothing abandoned) when one could be under way:
/// - `repo_busy`: an operation landed within `guard.quiet` (or the times
///   cannot be read);
/// - `working_copy_busy`: a JJ command holds a working copy's lock;
/// - `heads_moved`: the heads are no longer exactly `listed`, the single
///   head the cut was chosen from;
/// - `jj_running` / `process_list_failed`: any `jj` process runs, or the
///   listing failed, checked last, immediately before `run`.
pub(crate) fn guarded_abandon(
    repo: &Path,
    listed: &BTreeSet<String>,
    workspaces: &[Workspace],
    guard: &Guard,
    now: SystemTime,
    run: impl FnOnce() -> Result<(), String>,
) -> Result<Abandon, String> {
    let quiet = {
        let _span = crate::phase_telemetry::span("jj_op_history_quiet_check");
        last_operation_at(repo)
            .is_some_and(|at| now.duration_since(at).is_ok_and(|age| age >= guard.quiet))
    };
    if !quiet {
        return Ok(Abandon::Refused("repo_busy"));
    }
    let busy = {
        let _span = crate::phase_telemetry::span("jj_op_history_working_copy_probe");
        workspaces.iter().any(working_copy_busy)
    };
    if busy {
        return Ok(Abandon::Refused("working_copy_busy"));
    }
    if read_heads(repo).ok().as_ref() != Some(listed) {
        return Ok(Abandon::Refused("heads_moved"));
    }
    match (guard.jj_running)() {
        Ok(false) => {}
        Ok(true) => return Ok(Abandon::Refused("jj_running")),
        Err(error) => {
            crate::warn_unrecorded("list processes before a JJ abandon", Err::<(), _>(error));
            return Ok(Abandon::Refused("process_list_failed"));
        }
    }
    run()?;
    Ok(Abandon::Abandoned)
}

/// Drop all but the newest `keep` operations of the repository at
/// `main_root` with JJ itself, cutting below every operation in `pinned`.
/// Lists and chooses the cut without the broker's JJ workspace lock, then
/// holds it only for [`guarded_abandon`]; `held` receives how long.
pub(crate) fn abandon_with_jj(
    main_root: &Path,
    keep: u64,
    pinned: &BTreeSet<String>,
    workspaces: &[Workspace],
    guard: &Guard,
    held: &mut Duration,
) -> Result<Abandon, String> {
    let repo = main_root.join(".jj").join("repo");
    let Ok(heads) = read_heads(&repo) else {
        return Ok(Abandon::Refused("heads_moved"));
    };
    if heads.len() != 1 {
        // JJ merges divergent heads on its next command; wait for that.
        return Ok(Abandon::Refused("multiple_heads"));
    }
    let listed = crate::vcs::run_jj_in_canonical_checkout_within(
        main_root,
        &[
            "--ignore-working-copy",
            "op",
            "log",
            "--no-graph",
            "-T",
            "id ++ \"\\n\"",
        ],
        OP_LOG_LIMIT,
    )?;
    // Newest first; the root operation, last, is never a cut.
    let ids: Vec<&str> = listed
        .lines()
        .map(str::trim)
        .filter(|line| is_id(line) && !is_root(line))
        .collect();
    // Newest first: the listing must start at the head read before it.
    if ids.first().is_none_or(|first| !heads.contains(*first)) {
        return Ok(Abandon::Refused("heads_moved"));
    }
    let Some(cut) = choose_cut(&ids, keep, pinned) else {
        return Ok(Abandon::Pinned);
    };
    let cutoff = ids[cut];
    let spared = cut_spares(&repo, cutoff, pinned)
        .map_err(|error| format!("cannot walk below the cut: {}", error.reason()))?;
    if !spared {
        return Ok(Abandon::Pinned);
    }
    locked_abandon(main_root, &heads, workspaces, guard, held, || {
        crate::vcs::run_jj_in_canonical_checkout_within(
            main_root,
            &[
                "--ignore-working-copy",
                "op",
                "abandon",
                &format!("..{cutoff}"),
            ],
            ABANDON_LIMIT,
        )
        .map(|_| ())
    })
}

/// [`guarded_abandon`] (every check and `run`) under the broker's JJ
/// workspace lock; `held` receives how long it was held.
pub(crate) fn locked_abandon(
    main_root: &Path,
    listed: &BTreeSet<String>,
    workspaces: &[Workspace],
    guard: &Guard,
    held: &mut Duration,
    run: impl FnOnce() -> Result<(), String>,
) -> Result<Abandon, String> {
    let lock = {
        let _span = crate::phase_telemetry::span("jj_op_history_lock_wait");
        crate::jj_workspace_lock::acquire(
            main_root,
            "operation-history trim",
            crate::jj_workspace_lock::Patience::Total(WORKSPACE_LOCK_WAIT),
        )
    };
    let Ok(lock) = lock else {
        return Ok(Abandon::Refused("workspace_lock_busy"));
    };
    let held_since = Instant::now();
    let repo = main_root.join(".jj").join("repo");
    let abandoned = guarded_abandon(&repo, listed, workspaces, guard, SystemTime::now(), run);
    drop(lock);
    *held = held_since.elapsed();
    crate::phase_telemetry::add("jj_op_history_lock_held", *held);
    abandoned
}

/// One pass on the repository at `main_root` (`.jj/repo` below it).
pub(crate) fn run_pass(main_root: &Path, settings: &Settings, deadline: Instant) -> TrimSummary {
    let repo = main_root.join(".jj").join("repo");
    let marker = main_root.join(".aethyme").join("run").join(ABANDON_MARKER);
    let mut held = Duration::ZERO;
    let mut summary = trim(
        &Paths {
            repo: &repo,
            marker: &marker,
        },
        settings,
        SystemTime::now(),
        deadline,
        &mut Hooks {
            abandon: &mut |keep, pinned, workspaces| {
                abandon_with_jj(
                    main_root,
                    keep,
                    pinned,
                    workspaces,
                    &settings.guard,
                    &mut held,
                )
            },
            before_unlink: &mut crate::gc::unattended_pacing::before_unattended_unlink,
            after_unlink: &mut crate::gc::unattended_pacing::after_unattended_unlink,
        },
    );
    summary.lock_held_ms = held.as_millis() as u64;
    summary
}

/// How long until the next pass after `summary`. A pass stopped at a
/// missing workspace also asks the orphan workspace rule to run soon: on a
/// busy repository a session removes its checkout every few minutes, so
/// the trim almost never meets a moment with none missing, and waiting
/// [`IDLE_INTERVAL_MS`] after each stop let the op store grow from 4.8 to
/// 7.5 GB in an afternoon (measured 2026-12-14). The safety rule stands:
/// the pass still changes nothing while a workspace is missing.
fn next_pass_gap(main_root: &Path, summary: &TrimSummary) -> i64 {
    if summary.rule.skipped.as_deref() == Some(WalkError::WorkspaceMissing.reason()) {
        crate::jj_orphan_workspaces::request_pass_soon(main_root);
        crate::phase_telemetry::add("jj_op_history_orphan_pass_requested", Duration::ZERO);
        MISSING_WORKSPACE_RETRY_MS
    } else if summary.busy() {
        BUSY_INTERVAL_MS
    } else {
        IDLE_INTERVAL_MS
    }
}

fn attach_summary(summary: &TrimSummary) {
    crate::phase_telemetry::attach(
        "jj_op_history",
        serde_json::json!({
            "operation_files": summary.operation_files,
            "reachable_operations": summary.reachable_operations,
            "workspaces": summary.workspaces,
            "abandon": summary.abandon,
            "operations_abandoned": summary.operations_abandoned,
            "workspaces_remapped": summary.workspaces_remapped,
            "workspaces_unmapped": summary.workspaces_unmapped,
            "workspaces_stranded": summary.workspaces_stranded,
            "workspaces_advanced": summary.workspaces_advanced,
            "quarantine_restored": summary.quarantine_restored,
            "examined": summary.rule.examined,
            "files_deleted": summary.rule.removed,
            "operation_files_deleted": summary.operation_files_deleted,
            "view_files_deleted": summary.view_files_deleted,
            "bytes_deleted": summary.bytes_deleted,
            "lock_held_ms": summary.lock_held_ms,
            "kept_by_reason": summary.rule.kept_by_reason,
            "skipped": summary.rule.skipped,
        }),
    );
}

impl crate::Broker {
    /// One bounded pass of the JJ operation-history rule. Cheap when not due:
    /// one meta read. Off with `[cleanup] prune_stale_git_litter = false` or
    /// `jj_operation_history_keep = 0`, and off the platforms where JJ's
    /// working-copy lock cannot be taken.
    pub(crate) fn run_jj_op_history_lane(&self) -> Option<TrimSummary> {
        if !cfg!(unix) || !crate::ref_backlog::enabled(self.main_root()) {
            return None;
        }
        let keep = keep_setting(self.main_root());
        if keep == 0 {
            return None;
        }
        let now = crate::clock::epoch_ms();
        let due = self
            .store_ref()
            .meta_get(DUE_KEY)
            .ok()
            .flatten()
            .and_then(|text| text.parse::<i64>().ok())
            .is_none_or(|next| next <= now);
        if !due {
            return None;
        }
        let schedule = |gap: i64| {
            crate::warn_unrecorded(
                "schedule the JJ operation-history rule",
                self.store_ref()
                    .meta_set(DUE_KEY, &now.saturating_add(gap).to_string()),
            );
        };
        if !real_directory(&self.main_root().join(".jj").join("repo")) {
            schedule(IDLE_INTERVAL_MS);
            return None;
        }
        let _span = crate::phase_telemetry::span("jj_op_history_pass");
        let mut settings = Settings::new(keep, Mode::Apply);
        settings.abandon_allowed = self.concurrent_head_settled(now);
        let mut summary = run_pass(self.main_root(), &settings, Instant::now() + PASS_BUDGET);
        summary.at = now;
        if summary.abandon.as_deref() == Some("concurrent_head") {
            self.record_concurrent_head(now);
        }
        schedule(next_pass_gap(self.main_root(), &summary));
        attach_summary(&summary);
        crate::warn_unrecorded(
            "record the JJ operation-history summary",
            serde_json::to_string(&summary)
                .map_err(|error| error.to_string())
                .and_then(|text| {
                    self.store_ref()
                        .meta_set(SUMMARY_KEY, &text)
                        .map_err(|error| error.to_string())
                }),
        );
        Some(summary)
    }
}

/// A recorded `concurrent_head`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ConcurrentHead {
    pub(crate) at: i64,
    pub(crate) repository: String,
    /// When a later pass found a single head again (abandons resume).
    pub(crate) settled_at: Option<i64>,
}

impl crate::Broker {
    fn concurrent_head(&self) -> Option<ConcurrentHead> {
        self.store_ref()
            .meta_get(CONCURRENT_HEAD_KEY)
            .ok()
            .flatten()
            .and_then(|text| serde_json::from_str(&text).ok())
    }

    fn write_concurrent_head(&self, record: &ConcurrentHead) {
        crate::warn_unrecorded(
            "record the JJ concurrent-head outcome",
            serde_json::to_string(record)
                .map_err(|error| error.to_string())
                .and_then(|text| {
                    self.store_ref()
                        .meta_set(CONCURRENT_HEAD_KEY, &text)
                        .map_err(|error| error.to_string())
                }),
        );
    }

    /// Record a `concurrent_head` and say so loudly: abandons stay off until
    /// the heads are back to one, and `broker status` shows the advice.
    fn record_concurrent_head(&self, now: i64) {
        let repository = self.main_root().display().to_string();
        crate::phase_telemetry::add("jj_op_history_concurrent_head", Duration::ZERO);
        eprintln!(
            "warning: a JJ operation landed in {repository} while aethyme trimmed its operation history; run `jj op log` there and check for divergent changes"
        );
        self.write_concurrent_head(&ConcurrentHead {
            at: now,
            repository,
            settled_at: None,
        });
    }

    /// Whether abandoning may proceed: no unsettled `concurrent_head`, or
    /// its heads are back to one (recorded as settled).
    fn concurrent_head_settled(&self, now: i64) -> bool {
        let Some(mut record) = self.concurrent_head() else {
            return true;
        };
        if record.settled_at.is_some() {
            return true;
        }
        let repo = self.main_root().join(".jj").join("repo");
        if !matches!(read_heads(&repo), Ok(heads) if heads.len() == 1) {
            return false;
        }
        record.settled_at = Some(now);
        self.write_concurrent_head(&record);
        true
    }
}

/// `cleanup.jj-concurrent-head`: a JJ operation landed while the trim
/// abandoned history, so JJ may have merged forked history. Shown until
/// seven days after the heads are back to one.
pub(crate) fn status_advice(store: &crate::BrokerStore) -> Option<crate::StatusAdvice> {
    let record: ConcurrentHead = store
        .meta_get(CONCURRENT_HEAD_KEY)
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str(&text).ok())?;
    if record
        .settled_at
        .is_some_and(|at| crate::clock::epoch_ms() - at > CONCURRENT_HEAD_ADVICE_MS)
    {
        return None;
    }
    let mut evidence = vec![
        format!("repository: {}", record.repository),
        format!("recorded at: {}", record.at),
    ];
    evidence.push(match record.settled_at {
        Some(at) => format!("heads back to one at: {at}; abandons resumed"),
        None => "several operation heads remain; operation-history abandons are off".into(),
    });
    Some(crate::StatusAdvice {
        id: CONCURRENT_HEAD_ADVICE_ID,
        severity: crate::StatusAdviceSeverity::Warning,
        reason: "a JJ operation landed while the operation-history trim abandoned old operations, so JJ may have merged forked history",
        summary: format!(
            "a JJ operation landed in {} during an operation-history abandon; check it for divergent changes",
            record.repository
        ),
        session_id: None,
        queue_entry_id: None,
        evidence,
        commands: vec![
            format!("cd {} && jj op log", record.repository),
            "jj log   # divergent changes show as `??` beside their change id".into(),
        ],
    })
}

mod advance;
#[cfg(test)]
mod tests;
