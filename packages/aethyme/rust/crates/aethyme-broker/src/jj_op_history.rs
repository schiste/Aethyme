//! Bounded trimming of Jujutsu's operation history (`.jj/repo/op_store`).
//!
//! JJ never trims its operation log. Every operation stores a full view, and
//! a view lists every workspace, so in a repository whose broker checkouts
//! are JJ workspaces each operation costs about 1.5 MB: on the busiest
//! repository `op_store/views` reached 35 GB and 23,000 operations in ten
//! days (measured 2026-12-13).
//!
//! The rule keeps the newest [`DEFAULT_KEEP`] operations
//! (`[cleanup] jj_operation_history_keep`, `0` turns it off) and acts only
//! when the operation files exceed twice that, so it runs rarely. A pass
//! holds the broker's JJ workspace lock throughout (no `jj workspace add` or
//! `forget` runs beside it) and goes:
//!
//! 1. **Count** the files in `op_store/operations/` (one directory read). At
//!    or below the trigger the pass ends there.
//! 2. **Walk** every operation reachable from `op_heads/heads`, decoding each
//!    operation file (protobuf: field 1 the view id, field 2 the repeated
//!    parent ids, field 3 the metadata) and requiring its view file. A
//!    reachable operation or view that is missing or unreadable ends the pass
//!    before anything changes: the store is already damaged.
//! 3. **Abandon** when more than twice `keep` operations are reachable. Every
//!    workspace records the operation its working copy was last updated at
//!    (`.jj/working_copy/checkout`, field 2), and JJ loads that operation, and
//!    walks its ancestors, before any command in that workspace. So the cut is
//!    placed below every workspace's operation (never fewer than `keep` kept),
//!    and skipped (`workspace_pins_history`) when that would abandon fewer
//!    than `keep`. JJ itself then drops the older operations
//!    (`jj --ignore-working-copy op abandon ..<cut>`), which rewrites each kept
//!    operation under a new id with the same view and metadata; each
//!    workspace's recorded id is then remapped to its rewritten twin, under
//!    the working copy's own lock (`working_copy.lock`, JJ's protocol). The
//!    abandoning pass deletes nothing.
//! 4. **Delete** the files of `operations/` and `views/` that nothing
//!    protects, last modified at least [`MIN_AGE`] ago, at most
//!    [`FILES_PER_PASS`] per pass, each asking the unattended pacer first.
//!    Protected: everything reachable from the heads, and every workspace's
//!    recorded operation with all its ancestors that still exist (a
//!    workspace that could not be remapped keeps its history). The heads and
//!    the workspaces are re-read before every small batch, so an operation
//!    written meanwhile keeps everything it reaches.
//!
//! Never `jj util gc`: it runs `git gc --prune=<expiry>`, which can delete
//! objects concurrent agents have just written, and its default two-week
//! expiry frees nothing in a busy repository. Only `operations/` and `views/`
//! are deleted from; names that are not hex ids (JJ's temporary files) stay.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::ref_backlog::RuleSummary;

/// Broker meta key: the earliest epoch-ms the rule runs again.
const DUE_KEY: &str = "jj_op_history.next_due_ms";
/// Broker meta key: the last pass's summary ([`TrimSummary`]).
pub(crate) const SUMMARY_KEY: &str = "jj_op_history.summary";
/// Re-run gap after a pass that found nothing to do or could not decide.
const IDLE_INTERVAL_MS: i64 = 6 * 3_600_000;
/// Re-run gap after a pass that abandoned, deleted, stopped at its cap or
/// found the workspace lock busy.
const BUSY_INTERVAL_MS: i64 = 3_600_000;
/// `[cleanup]` key: operations kept; `0` turns the rule off.
pub(crate) const KEEP_CONFIG_KEY: &str = "jj_operation_history_keep";
/// The default of [`KEEP_CONFIG_KEY`].
pub(crate) const DEFAULT_KEEP: u64 = 1_000;
/// Smallest non-zero [`KEEP_CONFIG_KEY`]: `jj op log` and `jj undo` stay useful.
const MIN_KEEP: i64 = 100;
/// Largest [`KEEP_CONFIG_KEY`].
const MAX_KEEP: i64 = 1_000_000;
/// An unprotected file must be at least this old.
pub(crate) const MIN_AGE: Duration = Duration::from_secs(2 * 3600);
/// Files one pass deletes at most.
pub(crate) const FILES_PER_PASS: usize = 2_000;
/// Deletions between two re-reads of the heads and workspaces.
pub(crate) const RECHECK_EVERY: usize = 64;
/// One pass stops starting deletions after this long (it holds the
/// workspace lock, which `broker start` waits for).
const PASS_BUDGET: Duration = Duration::from_secs(30);
/// How long a pass waits for the broker's JJ workspace lock.
const WORKSPACE_LOCK_WAIT: Duration = Duration::from_secs(10);
/// How long a remap waits for one working copy's lock.
const WORKING_COPY_LOCK_WAIT: Duration = Duration::from_secs(2);
/// Largest operation, checkout or workspace-index file read.
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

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
    /// Workspaces with a working copy.
    pub(crate) workspaces: u64,
    /// Operations JJ abandoned (dry: would abandon at least).
    pub(crate) operations_abandoned: u64,
    /// Workspaces whose recorded operation was moved to its rewritten twin.
    pub(crate) workspaces_remapped: u64,
    /// Workspaces left at an operation no head reaches (their history stays).
    pub(crate) workspaces_unmapped: u64,
    pub(crate) operation_files_deleted: u64,
    pub(crate) view_files_deleted: u64,
    pub(crate) bytes_deleted: u64,
}

impl TrimSummary {
    /// Whether more work may remain, so the next pass comes sooner.
    fn busy(&self) -> bool {
        self.operations_abandoned > 0
            || self.rule.removed > 0
            || self.rule.skipped.as_deref() == Some("workspace_lock_busy")
            || self.rule.kept_by_reason.contains_key("pass_cap")
            || self.rule.kept_by_reason.contains_key("paced")
    }
}

/// Whether a pass changes anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Apply,
    /// Walk and count; abandon, remap and delete nothing.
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
}

impl Settings {
    pub(crate) fn new(keep: u64, mode: Mode) -> Self {
        Self {
            keep,
            min_age: MIN_AGE,
            cap: FILES_PER_PASS,
            recheck_every: RECHECK_EVERY,
            mode,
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
}

/// Why the protected set could not be established; nothing changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WalkError {
    HeadsUnreadable,
    NoHeads,
    OperationMissing,
    OperationUnreadable,
    ViewMissing,
    WorkspacesUnreadable,
    CheckoutUnreadable,
}

impl WalkError {
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::HeadsUnreadable => "operation_heads_unreadable",
            Self::NoHeads => "no_operation_heads",
            Self::OperationMissing => "reachable_operation_missing",
            Self::OperationUnreadable => "reachable_operation_unreadable",
            Self::ViewMissing => "reachable_view_missing",
            Self::WorkspacesUnreadable => "workspace_store_unreadable",
            Self::CheckoutUnreadable => "workspace_checkout_unreadable",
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
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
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

/// One decoded operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Operation {
    pub(crate) view: Option<String>,
    pub(crate) parents: Vec<String>,
    pub(crate) metadata: Vec<u8>,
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

fn read_bounded(path: &Path) -> Option<Vec<u8>> {
    let metadata = regular_file(path)?;
    if metadata.len() > MAX_FILE_BYTES {
        return None;
    }
    std::fs::read(path).ok()
}

/// A regular file (never a link), or `None`.
fn regular_file(path: &Path) -> Option<std::fs::Metadata> {
    std::fs::symlink_metadata(path)
        .ok()
        .filter(|metadata| metadata.file_type().is_file())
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
}

impl Workspace {
    fn checkout(&self) -> PathBuf {
        self.root.join(".jj").join("working_copy").join("checkout")
    }

    /// The operation its working copy was last updated at.
    fn operation(&self) -> Result<String, WalkError> {
        read_bounded(&self.checkout())
            .as_deref()
            .and_then(checkout_operation)
            .map(|(id, _)| id)
            .ok_or(WalkError::CheckoutUnreadable)
    }
}

/// The workspaces JJ itself lists for `repo` (`workspace_store/index`: repeated field 1 of
/// {1: name, 2: path relative to `repo`}) whose working copy exists. A
/// workspace whose directory is gone is skipped; JJ cannot load it either.
pub(crate) fn list_workspaces(repo: &Path) -> Result<Vec<Workspace>, WalkError> {
    let bytes = read_bounded(&repo.join("workspace_store").join("index"))
        .ok_or(WalkError::WorkspacesUnreadable)?;
    let mut workspaces = Vec::new();
    for (field, range) in length_delimited(&bytes).ok_or(WalkError::WorkspacesUnreadable)? {
        if field != 1 {
            continue;
        }
        let entry = &bytes[range];
        let (mut name, mut path) = (None, None);
        for (field, range) in length_delimited(entry).ok_or(WalkError::WorkspacesUnreadable)? {
            let text = std::str::from_utf8(&entry[range])
                .map_err(|_| WalkError::WorkspacesUnreadable)?
                .to_string();
            match field {
                1 => name = Some(text),
                2 => path = Some(text),
                _ => {}
            }
        }
        let (Some(name), Some(path)) = (name, path) else {
            return Err(WalkError::WorkspacesUnreadable);
        };
        let root = repo.join(path);
        let workspace = Workspace { name, root };
        // `symlink_metadata` (no link followed) on the directory chain is
        // left to `read_bounded`, which refuses a linked `checkout`.
        if workspace.root.join(".jj").join("working_copy").is_dir() {
            workspaces.push(workspace);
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
        self.extend(repo, heads.into_iter().collect(), true)
    }

    /// Also each workspace's recorded operation with every ancestor that
    /// still exists: what JJ loads before a command in that workspace.
    fn extend_from_workspaces(&mut self, repo: &Path) -> Result<(), WalkError> {
        for workspace in list_workspaces(repo)? {
            let operation = workspace.operation()?;
            self.extend(repo, vec![operation], false)?;
        }
        Ok(())
    }

    /// Heads and workspaces, re-read.
    fn refresh(&mut self, repo: &Path) -> Result<(), WalkError> {
        self.extend_from_heads(repo)?;
        self.extend_from_workspaces(repo)
    }

    /// Walk from `starts`. `strict`: a missing or unreadable operation or
    /// view is an error. Otherwise the walk protects what exists and stops
    /// where history is already gone.
    fn extend(&mut self, repo: &Path, starts: Vec<String>, strict: bool) -> Result<(), WalkError> {
        let views = store(repo).join("views");
        let mut stack = starts;
        while let Some(id) = stack.pop() {
            if self.operations.contains(&id) {
                continue;
            }
            let path = store(repo).join("operations").join(&id);
            if regular_file(&path).is_none() {
                if is_root(&id) {
                    self.operations.insert(id);
                    continue;
                }
                if strict {
                    return Err(WalkError::OperationMissing);
                }
                continue;
            }
            let operation = read_operation(repo, &id);
            let Some(operation) =
                operation.filter(|operation| operation.view.as_deref().is_some_and(is_id))
            else {
                if strict {
                    return Err(WalkError::OperationUnreadable);
                }
                self.operations.insert(id);
                continue;
            };
            let view = operation.view.unwrap_or_default();
            if regular_file(&views.join(&view)).is_none() && strict {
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

/// Drop all but the newest `keep` operations, never one of `pinned`.
pub(crate) type AbandonHook<'a> = dyn FnMut(u64, &BTreeSet<String>) -> Result<Abandon, String> + 'a;

/// The seams of one pass.
pub(crate) struct Hooks<'a> {
    /// Drop all but the newest `keep` operations, never abandoning one of
    /// `pinned` (operations workspaces record).
    pub(crate) abandon: &'a mut AbandonHook<'a>,
    pub(crate) before_unlink: &'a mut dyn FnMut(Option<Instant>) -> bool,
    pub(crate) after_unlink: &'a mut dyn FnMut(u64),
}

/// One pass over the JJ repository directory `repo` (`<root>/.jj/repo`).
/// The caller holds the broker's JJ workspace lock.
pub(crate) fn trim(
    repo: &Path,
    settings: &Settings,
    now: SystemTime,
    deadline: Instant,
    hooks: &mut Hooks<'_>,
) -> TrimSummary {
    let mut summary = TrimSummary {
        rule: RuleSummary {
            ran: true,
            ..RuleSummary::default()
        },
        dry_run: settings.mode == Mode::DryRun,
        ..TrimSummary::default()
    };
    let count = {
        let _span = crate::phase_telemetry::span("jj_op_history_count");
        count_operation_files(repo)
    };
    let Some(count) = count else {
        summary.rule.skip("operations_unreadable");
        return summary;
    };
    summary.operation_files = count;
    if count <= settings.trigger() {
        return summary;
    }
    let walked = {
        let _span = crate::phase_telemetry::span("jj_op_history_walk");
        Protected::from_heads(repo).and_then(|reachable| {
            let workspaces = list_workspaces(repo)?;
            let recorded = workspaces
                .iter()
                .map(Workspace::operation)
                .collect::<Result<Vec<_>, _>>()?;
            Ok((reachable, workspaces, recorded))
        })
    };
    let (reachable, workspaces, recorded) = match walked {
        Ok(walked) => walked,
        Err(error) => {
            summary.rule.skip(error.reason());
            return summary;
        }
    };
    summary.workspaces = workspaces.len() as u64;
    let reachable_before = reachable.operation_count();
    summary.reachable_operations = reachable_before;
    if reachable_before > settings.trigger() {
        if settings.mode == Mode::DryRun {
            summary.operations_abandoned = reachable_before - settings.keep;
        } else {
            abandon_and_remap(
                repo,
                settings,
                &reachable,
                &workspaces,
                &recorded,
                hooks,
                &mut summary,
            );
            // The abandoned files stay until a later pass (module docs).
            return summary;
        }
    }
    let protected = {
        let _span = crate::phase_telemetry::span("jj_op_history_walk");
        let mut protected = reachable;
        protected.extend_from_workspaces(repo).map(|()| protected)
    };
    let mut protected = match protected {
        Ok(protected) => protected,
        Err(error) => {
            summary.rule.skip(error.reason());
            return summary;
        }
    };
    let _span = crate::phase_telemetry::span("jj_op_history_delete");
    delete_unprotected(
        repo,
        &mut protected,
        settings,
        now,
        deadline,
        hooks,
        &mut summary,
    );
    summary
}

fn abandon_and_remap(
    repo: &Path,
    settings: &Settings,
    reachable: &Protected,
    workspaces: &[Workspace],
    recorded: &[String],
    hooks: &mut Hooks<'_>,
    summary: &mut TrimSummary,
) {
    let pinned: BTreeSet<String> = recorded
        .iter()
        .filter(|id| reachable.operations.contains(*id))
        .cloned()
        .collect();
    let abandoned = {
        let _span = crate::phase_telemetry::span("jj_op_history_abandon");
        (hooks.abandon)(settings.keep, &pinned)
    };
    match abandoned {
        Ok(Abandon::Abandoned) => {}
        Ok(Abandon::Pinned) => {
            summary.rule.skip("workspace_pins_history");
            return;
        }
        Err(error) => {
            summary.rule.skip("abandon_failed");
            crate::warn_unrecorded("trim the JJ operation history", Err::<(), _>(error));
            return;
        }
    }
    let rewalked = {
        let _span = crate::phase_telemetry::span("jj_op_history_walk");
        Protected::from_heads(repo)
    };
    let after = match rewalked {
        Ok(after) => after,
        Err(error) => {
            summary.rule.skip(error.reason());
            return;
        }
    };
    summary.reachable_operations = after.operation_count();
    summary.operations_abandoned = reachable
        .operation_count()
        .saturating_sub(summary.reachable_operations);
    let _span = crate::phase_telemetry::span("jj_op_history_remap");
    let twins = twins(repo, &after);
    for workspace in workspaces {
        match remap_workspace(repo, workspace, &after, &twins) {
            Remap::Current => {}
            Remap::Moved => summary.workspaces_remapped += 1,
            Remap::Unmapped => summary.workspaces_unmapped += 1,
        }
    }
}

/// Reachable operations by (view id, metadata); `None` when ambiguous.
type Twins = HashMap<(String, Vec<u8>), Option<String>>;

/// Each reachable operation by (view id, metadata), the identity `jj op
/// abandon` keeps when it rewrites an operation. `None` when two share it.
fn twins(repo: &Path, reachable: &Protected) -> Twins {
    let mut twins = Twins::new();
    for id in &reachable.operations {
        let Some(operation) = read_operation(repo, id) else {
            continue;
        };
        let Some(view) = operation.view else { continue };
        twins
            .entry((view, operation.metadata))
            .and_modify(|twin| *twin = None)
            .or_insert_with(|| Some(id.clone()));
    }
    twins
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Remap {
    /// Already at a reachable operation.
    Current,
    Moved,
    /// No unique twin, an unreadable file or a busy working copy: the
    /// workspace keeps its history (protected) and JJ reports it stale.
    Unmapped,
}

fn remap_workspace(
    repo: &Path,
    workspace: &Workspace,
    reachable: &Protected,
    twins: &Twins,
) -> Remap {
    // Only real directories: a linked `.jj` or `working_copy` could point
    // the rewrite (or the lock file) at another repository's files.
    let metadata = workspace.root.join(".jj");
    let working_copy = metadata.join("working_copy");
    let real_directory = |path: &Path| {
        std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_dir())
    };
    if !real_directory(&metadata) || !real_directory(&working_copy) {
        return Remap::Unmapped;
    }
    let lock_path = working_copy.join("working_copy.lock");
    with_working_copy_lock(&lock_path, WORKING_COPY_LOCK_WAIT, || {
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
        let Some(operation) = read_operation(repo, &old) else {
            return Remap::Unmapped;
        };
        let Some(view) = operation.view else {
            return Remap::Unmapped;
        };
        let Some(Some(twin)) = twins.get(&(view, operation.metadata)) else {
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
    .unwrap_or(Remap::Unmapped)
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
/// (created exclusively, never through a link), synced, then renamed over it.
fn replace_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;

    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let temporary = path.with_file_name(format!(
        ".checkout.aethyme-remap.{}.{nanos}.tmp",
        std::process::id()
    ));
    let mut file =
        no_follow(std::fs::OpenOptions::new().write(true).create_new(true)).open(&temporary)?;
    let written = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

/// Run `body` holding a JJ working copy's lock file the way JJ does on Unix:
/// `flock` the file, confirm the path still names the locked file, and
/// unlink it before unlocking. `None` when it stays busy for `wait`.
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
                    .zip(std::fs::metadata(path).ok())
                    .is_some_and(|(held, named)| {
                        held.ino() == named.ino() && held.dev() == named.dev()
                    });
                if same {
                    let result = body();
                    let _ = std::fs::remove_file(path);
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

struct Candidate {
    kind: Kind,
    id: String,
    path: PathBuf,
    bytes: u64,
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
            });
        }
    }
    // Views first: they hold the bytes.
    found.sort_by(|left, right| (left.kind, &left.id).cmp(&(right.kind, &right.id)));
    Some(found)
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
    let recheck_every = settings.recheck_every.max(1);
    for (index, candidate) in found.iter().enumerate() {
        if index % recheck_every == 0
            && let Err(error) = protected.refresh(repo)
        {
            // Stop: an operation written meanwhile could not be followed.
            summary.rule.skip(error.reason());
            for _ in index..found.len() {
                summary.rule.keep("walk_failed");
            }
            return;
        }
        if protected.holds(candidate.kind, &candidate.id) {
            summary.rule.keep("protected_now");
            continue;
        }
        if summary.rule.removed as usize >= settings.cap || Instant::now() >= deadline {
            summary.rule.keep("pass_cap");
            continue;
        }
        if settings.mode == Mode::Apply {
            if !(hooks.before_unlink)(Some(deadline)) {
                summary.rule.keep("paced");
                continue;
            }
            match std::fs::remove_file(&candidate.path) {
                Ok(()) => (hooks.after_unlink)(candidate.bytes),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    summary.rule.keep("remove_failed");
                    continue;
                }
            }
        }
        summary.rule.removed += 1;
        summary.bytes_deleted += candidate.bytes;
        match candidate.kind {
            Kind::View => summary.view_files_deleted += 1,
            Kind::Operation => summary.operation_files_deleted += 1,
        }
    }
}

/// Drop all but the newest `keep` operations of the repository at
/// `main_root` with JJ itself, cutting below every operation in `pinned`.
pub(crate) fn abandon_with_jj(
    main_root: &Path,
    keep: u64,
    pinned: &BTreeSet<String>,
) -> Result<Abandon, String> {
    let listed = crate::vcs::run_jj_in_canonical_checkout(
        main_root,
        &[
            "--ignore-working-copy",
            "op",
            "log",
            "--no-graph",
            "-T",
            "id ++ \"\\n\"",
        ],
    )?;
    // Newest first; the root operation, last, is never a cut.
    let ids: Vec<&str> = listed
        .lines()
        .map(str::trim)
        .filter(|line| is_id(line) && !is_root(line))
        .collect();
    let keep = usize::try_from(keep).unwrap_or(usize::MAX);
    let deepest_pin = ids
        .iter()
        .rposition(|id| pinned.contains(*id))
        .map_or(0, |position| position + 1);
    let cut = keep.max(deepest_pin);
    // Abandoning fewer than `keep` would rewrite the history for little.
    if ids.len().saturating_sub(cut) < keep.max(1) {
        return Ok(Abandon::Pinned);
    }
    let cutoff = ids[cut];
    // `..cutoff` abandons the cutoff and all its ancestors: none may be a
    // workspace's operation.
    let mut doomed = Protected::default();
    doomed
        .extend(
            &main_root.join(".jj").join("repo"),
            vec![cutoff.to_string()],
            true,
        )
        .map_err(|error| format!("cannot walk below the cut: {}", error.reason()))?;
    if pinned.iter().any(|id| doomed.operations.contains(id)) {
        return Ok(Abandon::Pinned);
    }
    crate::vcs::run_jj_in_canonical_checkout(
        main_root,
        &[
            "--ignore-working-copy",
            "op",
            "abandon",
            &format!("..{cutoff}"),
        ],
    )
    .map(|_| Abandon::Abandoned)
}

/// One locked pass on the repository at `main_root` (`.jj/repo` below it).
pub(crate) fn run_pass(main_root: &Path, settings: &Settings, deadline: Instant) -> TrimSummary {
    let repo = main_root.join(".jj").join("repo");
    let lock = crate::vcs::jj_workspace_lock_within(main_root, WORKSPACE_LOCK_WAIT);
    let Ok(_lock) = lock else {
        let mut summary = TrimSummary {
            rule: RuleSummary {
                ran: true,
                ..RuleSummary::default()
            },
            dry_run: settings.mode == Mode::DryRun,
            ..TrimSummary::default()
        };
        summary.rule.skip("workspace_lock_busy");
        return summary;
    };
    trim(
        &repo,
        settings,
        SystemTime::now(),
        deadline,
        &mut Hooks {
            abandon: &mut |keep, pinned| abandon_with_jj(main_root, keep, pinned),
            before_unlink: &mut crate::gc::unattended_pacing::before_unattended_unlink,
            after_unlink: &mut crate::gc::unattended_pacing::after_unattended_unlink,
        },
    )
}

fn attach_summary(summary: &TrimSummary) {
    crate::phase_telemetry::attach(
        "jj_op_history",
        serde_json::json!({
            "operation_files": summary.operation_files,
            "reachable_operations": summary.reachable_operations,
            "workspaces": summary.workspaces,
            "operations_abandoned": summary.operations_abandoned,
            "workspaces_remapped": summary.workspaces_remapped,
            "workspaces_unmapped": summary.workspaces_unmapped,
            "examined": summary.rule.examined,
            "files_deleted": summary.rule.removed,
            "operation_files_deleted": summary.operation_files_deleted,
            "view_files_deleted": summary.view_files_deleted,
            "bytes_deleted": summary.bytes_deleted,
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
        let repo = self.main_root().join(".jj").join("repo");
        if !std::fs::symlink_metadata(&repo).is_ok_and(|metadata| metadata.is_dir()) {
            schedule(IDLE_INTERVAL_MS);
            return None;
        }
        let _span = crate::phase_telemetry::span("jj_op_history_pass");
        let mut summary = run_pass(
            self.main_root(),
            &Settings::new(keep, Mode::Apply),
            Instant::now() + PASS_BUDGET,
        );
        summary.at = now;
        schedule(if summary.busy() {
            BUSY_INTERVAL_MS
        } else {
            IDLE_INTERVAL_MS
        });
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

#[cfg(test)]
mod tests;
