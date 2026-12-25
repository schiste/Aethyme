//! One ledger of everything Aethyme stores on a host, with a hard budget per
//! class, a total per root and a free-space floor per volume.
//!
//! Roots are exact paths, never guessed from names: the host state directory,
//! the host cache directory, each repository's configured worktree root (as
//! its broker registers it), and storage directories an owner adopted with
//! `aethyme storage adopt`, which writes the [`STORAGE_ROOT_MARKER`] a root
//! must carry. A repository's `.aethyme/` is never a root.
//!
//! Inside a root, a top-level entry gets a class only by an exact name, or an
//! exact generated pattern with a validated suffix, and only in the one kind
//! of root where Aethyme creates it ([`classify`]). Anything else is
//! `unclassified`: listed, never deleted.
//!
//! Sizes are never measured inside a command. The detached worker
//! ([`check::run_worker_pass`]) measures evictable entries with a deadline
//! checked inside the walk and a persisted, resumable cursor; it never
//! crosses a mount point and never walks a class it does not remove
//! (worktrees are counted from their directory entries only). A small
//! summary is all a command reads ([`check::command_start`]).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub mod archive_floor;
pub mod artifact_age;
mod atomic_write;
mod budget_limits;
mod budgets;
pub mod check;
mod classes;
mod classification;
pub mod cli;
mod clock;
pub mod evict;
pub mod gate_prune;
pub mod gone_prune;
#[cfg(test)]
mod gone_prune_tests;
pub mod host_temp;
pub mod landing;
mod over_budget;
mod persistence;
pub mod placement;
mod policies;
mod records;
mod report_types;
#[cfg(test)]
mod tests;

pub(crate) use atomic_write::write_atomically;
pub use budgets::Budgets;
pub use classes::Class;
pub use classes::Policy;
pub use classes::RootKind;
use classification::all;
pub use classification::classify;
pub use classification::is_quick_test_pool;
#[cfg(unix)]
pub(crate) use clock::ctime_ms;
#[cfg(not(unix))]
pub(crate) use clock::ctime_ms;
pub(crate) use clock::mtime_ms;
pub(crate) use clock::now_ms;
pub use over_budget::root_kind_name;
pub use over_budget::update_over_budget_clock;
pub use persistence::Ledger;
pub use policies::NODE_COMPILE_CACHE_EXPIRY;
pub use policies::NODE_COMPILE_CACHE_PAST_DAY_IDLE;
pub use policies::RELEASE_VERIFICATION_DIRECTORY;
pub use policies::RELEASE_VERIFICATION_EXPIRY;
pub use policies::entry_policy;
pub use policies::policy;
pub use records::Child;
pub use records::Item;
pub use records::Root;
pub use records::Walk;
pub use report_types::ArchiveTelemetry;
pub use report_types::ClassTelemetry;
pub use report_types::PassReport;
pub use report_types::Volume;

/// The ledger file in the host state directory.
pub const LEDGER_FILE: &str = "storage-ledger.json";

/// The small summary every command reads.
pub const SUMMARY_FILE: &str = "storage-ledger-summary.json";

/// Optional owner overrides of the budgets.
pub const BUDGET_FILE: &str = "storage.toml";

/// Producers' notes of entries they wrote (`<host state>/storage-ledger-dirty`).
pub const DIRTY_DIRECTORY: &str = "storage-ledger-dirty";

/// The file `aethyme storage adopt` writes into a storage root.
pub const STORAGE_ROOT_MARKER: &str = ".aethyme-storage-root";

const LEDGER_SCHEMA: u32 = 2;

const GIB: u64 = 1024 * 1024 * 1024;

const MIB: u64 = 1024 * 1024;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

const HOUR: Duration = Duration::from_secs(60 * 60);

/// The default of `[budget] artifact_max_age_hours`.
pub const DEFAULT_ARTIFACT_MAX_AGE_HOURS: u64 = 24;

/// Directory entries counted for a class that is not walked.
const COUNT_LIMIT: u64 = 100_000;

/// How often a walk refreshes the worker's heartbeat.
pub(crate) const BEAT_EVERY: Duration = Duration::from_secs(1);

/// Per-repository checkout counts the retirement lane writes after each run,
/// one file per repository (`<host state>/storage-ledger-checkouts/<sha256 of
/// the repository root>.json`, so two repositories never overwrite each
/// other), shown as the `checkouts` class of `aethyme storage status`. Counts
/// only: checkout folders are never walked for bytes; the bytes are those the
/// deleter measured while removing stripped directories.
pub const CHECKOUTS_DIRECTORY: &str = "storage-ledger-checkouts";

/// One repository's checkout counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckoutCounts {
    /// Checkout folders on disk the broker knows of.
    pub folders: usize,
    /// Of those, folders of closed or cleaned sessions no open session uses.
    pub closed_folders: usize,
    /// Of those, folders still holding a top-level catalogued regenerable
    /// directory.
    pub closed_with_regenerable: usize,
    /// Bytes the deleter freed removing stripped directories, all runs.
    pub bytes_freed_by_strip: u64,
    pub last_checkouts_stripped: usize,
    pub last_directories_stripped: usize,
    pub observed_at_ms: i64,
    /// Today (UTC): sessions created and checkouts retired, so throughput
    /// against arrivals is visible.
    #[serde(default)]
    pub sessions_created_today: usize,
    #[serde(default)]
    pub checkouts_retired_today: usize,
    /// The UTC day number those two counts belong to; `None` from a release
    /// that did not record it (then the day of `observed_at_ms`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub today: Option<i64>,
    /// The repository's worktree root (the directory holding its checkouts).
    #[serde(default)]
    pub worktree_root: String,
    /// Open sessions' checkouts, how many of them the idle strip has
    /// measured, the bytes of regenerable directories (dependency trees)
    /// measured in those, and the estimate for all of them: the measured
    /// bytes plus the mean of the measured checkouts still holding bytes for
    /// each one not measured. Measured in small, paced slices by the idle
    /// strip, never in one walk; checkout files Git tracks are not counted.
    #[serde(default)]
    pub open_checkouts: usize,
    #[serde(default)]
    pub sampled_checkouts: usize,
    #[serde(default)]
    pub measured_checkout_bytes: u64,
    /// `None` while no open checkout has been measured (unmeasured, not zero).
    /// Left out of the JSON when `None`, so older readers (a `u64` with a
    /// default) read it as absent rather than failing on `null`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_checkout_bytes: Option<u64>,
}

/// One repository's recorded counts, with the repository it names.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct CheckoutCountsRecord {
    repository: String,
    counts: CheckoutCounts,
}

/// Read the latest atomic records on every call. Keep the directory order
/// when collecting duplicate repository keys, even when reads finish out of
/// order. Small ledgers avoid the thread startup cost.
fn repository_records<T: serde::de::DeserializeOwned + Send>(directory: PathBuf) -> Vec<T> {
    let Ok(listing) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let entries: Vec<_> = listing
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".json"))
        .collect();
    let read = |entry: &fs::DirEntry| {
        let bytes = fs::read(entry.path()).ok()?;
        serde_json::from_slice::<T>(&bytes).ok()
    };
    if entries.len() < 64 {
        entries.iter().filter_map(read).collect()
    } else {
        crate::worktree_report::inspect_in_parallel(&entries, read)
            .into_iter()
            .flatten()
            .collect()
    }
}

/// The checkout counts of every repository that recorded them, by
/// repository.
pub fn checkout_counts(host_state: &Path) -> BTreeMap<String, CheckoutCounts> {
    let _span = crate::phase_telemetry::span("storage_ledger_checkout_counts");
    repository_records::<CheckoutCountsRecord>(host_state.join(CHECKOUTS_DIRECTORY))
        .into_iter()
        .map(|record| {
            let mut counts = record.counts;
            // A repository idle since yesterday still says yesterday's
            // "today": its counts are not part of this day.
            let day = |ms: i64| ms.div_euclid(86_400_000);
            let recorded = counts.today.unwrap_or(day(counts.observed_at_ms));
            if recorded != day(crate::clock::epoch_ms()) {
                counts.sessions_created_today = 0;
                counts.checkouts_retired_today = 0;
            }
            (record.repository, counts)
        })
        .collect()
}

/// Record `repository`'s checkout counts in its own file, written
/// atomically: only this repository's worker writes it.
pub fn record_checkout_counts(
    host_state: &Path,
    repository: &str,
    counts: CheckoutCounts,
) -> io::Result<()> {
    use sha2::Digest as _;
    let directory = host_state.join(CHECKOUTS_DIRECTORY);
    fs::create_dir_all(&directory)?;
    let name = format!("{:x}.json", sha2::Sha256::digest(repository.as_bytes()));
    let bytes = serde_json::to_vec(&CheckoutCountsRecord {
        repository: repository.to_string(),
        counts,
    })
    .map_err(io::Error::other)?;
    write_atomically(&directory.join(name), &bytes)
}

/// Per-repository session scratch usage the retirement lane writes after each
/// run, one file per repository (`<host state>/storage-ledger-session-scratch/
/// <sha256 of the repository root>.json`), shown as the `session_scratch`
/// class of `aethyme storage status`. The directories live in each
/// repository's worktree pools and are removed with their session by the
/// checkout retirement lane, never by the storage worker.
pub const SESSION_SCRATCH_DIRECTORY: &str = "storage-ledger-session-scratch";

/// Above this much scratch in one repository, `broker status` advises.
pub const SESSION_SCRATCH_ADVICE_BYTES: u64 = 16 * GIB;

/// Above this much in one scratch directory, `broker status` advises.
pub const SESSION_SCRATCH_ADVICE_ONE_BYTES: u64 = 8 * GIB;

/// Finished command runs awaiting removal, in one repository, at or above
/// which `broker status` advises.
pub const COMMAND_TEMP_BACKLOG_ADVICE_RUNS: usize = 64;

/// Bytes of finished command runs awaiting removal, in one repository, at
/// or above which `broker status` advises.
pub const COMMAND_TEMP_BACKLOG_ADVICE_BYTES: u64 = 4 * GIB;

/// One repository's session scratch usage.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionScratchUsage {
    /// Recorded scratch directories (live, or waiting to be retired).
    pub directories: usize,
    /// Allocated bytes measured in them (a lower bound when `partial`).
    pub bytes: u64,
    pub largest_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub largest_session_id: Option<i64>,
    /// Directories the last retirement attempt kept (in use, refused).
    pub kept: usize,
    /// Of those, directories kept because they are not the one recorded or
    /// could not be re-identified after a remount: no retry lifts that.
    #[serde(default)]
    pub refused: usize,
    /// The measurement stopped at its budget.
    pub partial: bool,
    /// Bytes the deleter freed removing scratch directories, all runs.
    pub bytes_freed_total: u64,
    pub observed_at_ms: i64,
    /// Finished command runs ([`crate::command_temp`]) awaiting removal by
    /// the retirement run, and the bytes their finish measured.
    #[serde(default)]
    pub finished_runs: usize,
    #[serde(default)]
    pub finished_run_bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct SessionScratchRecord {
    repository: String,
    usage: SessionScratchUsage,
}

/// The session scratch usage of every repository that recorded it.
pub fn session_scratch_usage(host_state: &Path) -> BTreeMap<String, SessionScratchUsage> {
    let _span = crate::phase_telemetry::span("storage_ledger_session_scratch_usage");
    repository_records::<SessionScratchRecord>(host_state.join(SESSION_SCRATCH_DIRECTORY))
        .into_iter()
        .map(|record| (record.repository, record.usage))
        .collect()
}

/// Record `repository`'s session scratch usage in its own file, written
/// atomically: only this repository's worker writes it.
pub fn record_session_scratch_usage(
    host_state: &Path,
    repository: &str,
    usage: SessionScratchUsage,
) -> io::Result<()> {
    use sha2::Digest as _;
    let directory = host_state.join(SESSION_SCRATCH_DIRECTORY);
    fs::create_dir_all(&directory)?;
    let name = format!("{:x}.json", sha2::Sha256::digest(repository.as_bytes()));
    let bytes = serde_json::to_vec(&SessionScratchRecord {
        repository: repository.to_string(),
        usage,
    })
    .map_err(io::Error::other)?;
    write_atomically(&directory.join(name), &bytes)
}

/// Per-repository recovery archive usage the retirement lane writes after
/// each run (`<host state>/storage-ledger-recovery-archives/<sha256 of the
/// repository root>.json`): bytes and counts by location (the pool's volume,
/// where new archives go, and host state, where older ones stay), the
/// repository's bound and what the bound removed. Shown as
/// `recovery_archives_by_location` by `aethyme storage status`.
pub const RECOVERY_ARCHIVE_USAGE_DIRECTORY: &str = "storage-ledger-recovery-archives";

/// Archives in one location.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveLocationUsage {
    pub archives: usize,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
}

/// One repository's recovery archives against its bound.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryArchiveUsage {
    /// Archives on the pool's volume (where new ones are written).
    pub pool: ArchiveLocationUsage,
    /// Archives in host state (written before the move; still restorable).
    pub host_state: ArchiveLocationUsage,
    /// Archives on adopted storage roots (`storage.toml` `[placement]`).
    #[serde(default)]
    pub storage: ArchiveLocationUsage,
    /// `[cleanup] recovery_archive_bound_gib` in bytes (`0`: off).
    pub bound_bytes: u64,
    pub over_bound: bool,
    /// Archives holding work that exists nowhere else, kept although the
    /// total is over the bound.
    pub unique_kept_over_bound: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unique_kept_sessions: Vec<i64>,
    /// Removed for size by the last pass.
    pub evicted: usize,
    pub evicted_bytes: u64,
    /// Removed for size, all passes.
    #[serde(default)]
    pub evicted_total: usize,
    #[serde(default)]
    pub evicted_bytes_total: u64,
    /// The measurement stopped at its deadline (a lower bound).
    pub partial: bool,
    /// Every archive found is in the total, measured by this pass or counted
    /// with the size an earlier pass measured (so it can be true of a
    /// `partial` pass). A record from before this field reads as not known.
    #[serde(default)]
    pub total_known: bool,
    /// `total_known` is false for one reason alone: a pool seen before is
    /// absent.
    #[serde(default)]
    pub only_pool_absent: bool,
    /// Removals made some and stopped on their budget with archives past
    /// their retention age left to try.
    #[serde(default)]
    pub eviction_unfinished: bool,
    pub observed_at_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct RecoveryArchiveUsageRecord {
    repository: String,
    usage: RecoveryArchiveUsage,
}

/// The recovery archive usage of every repository that recorded it.
pub fn recovery_archive_usage(host_state: &Path) -> BTreeMap<String, RecoveryArchiveUsage> {
    let _span = crate::phase_telemetry::span("storage_ledger_recovery_archive_usage");
    repository_records::<RecoveryArchiveUsageRecord>(
        host_state.join(RECOVERY_ARCHIVE_USAGE_DIRECTORY),
    )
    .into_iter()
    .map(|record| (record.repository, record.usage))
    .collect()
}

/// Record `repository`'s recovery archive usage in its own file, written
/// atomically: only this repository's worker writes it.
pub fn record_recovery_archive_usage(
    host_state: &Path,
    repository: &str,
    usage: RecoveryArchiveUsage,
) -> io::Result<()> {
    use sha2::Digest as _;
    let directory = host_state.join(RECOVERY_ARCHIVE_USAGE_DIRECTORY);
    fs::create_dir_all(&directory)?;
    let name = format!("{:x}.json", sha2::Sha256::digest(repository.as_bytes()));
    let bytes = serde_json::to_vec(&RecoveryArchiveUsageRecord {
        repository: repository.to_string(),
        usage,
    })
    .map_err(io::Error::other)?;
    write_atomically(&directory.join(name), &bytes)
}

/// One measured archive in [`ArchiveBoundState`]: a complete archive
/// never changes, so its size, measured once, stays valid while the same
/// archive (same path, same creation time) is there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeasuredArchiveSize {
    pub created_at_ms: i64,
    pub bytes: u64,
}

/// An archive the broker cannot vouch for, in [`ArchiveBoundState`]: its
/// content may change, so it is walked again whenever a pass reaches it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnownedArchiveSize {
    /// What the last completed walk found, if any: counted in the total of
    /// a pass that could not walk it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    /// When that walk completed; `0` once a later walk failed. Past
    /// [`UNOWNED_SIZE_FRESH_MS`] the bytes still count, but the total is
    /// not known.
    #[serde(default)]
    pub measured_at_ms: i64,
    /// When a walk was last tried: the one tried longest ago goes first, so
    /// one that is always too large cannot hold back the others.
    #[serde(default)]
    pub tried_at_ms: i64,
}

/// How long the size of an archive the broker cannot vouch for stands in for
/// a new walk: it may have grown since.
pub const UNOWNED_SIZE_FRESH_MS: i64 = 24 * 60 * 60 * 1_000;

impl UnownedArchiveSize {
    /// Whether the size is recent enough for a known total.
    pub fn fresh(&self, now_ms: i64) -> bool {
        self.bytes.is_some()
            && now_ms >= self.measured_at_ms
            && now_ms - self.measured_at_ms < UNOWNED_SIZE_FRESH_MS
    }
}

fn recovery_archive_sizes_path(host_state: &Path, repository: &str) -> PathBuf {
    use sha2::Digest as _;
    // Beside the usage record, with an extension the usage reader skips.
    host_state
        .join(RECOVERY_ARCHIVE_USAGE_DIRECTORY)
        .join(format!(
            "{:x}.archive-sizes",
            sha2::Sha256::digest(repository.as_bytes())
        ))
}

/// What `repository`'s archive bound pass carries from one run to the
/// next, so a large backlog is worked through over several runs instead of
/// redone (or stalled on) every run. Paths are archive directories.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveBoundState {
    /// Sizes measured before. Only completed walks of archives the broker
    /// owns are kept; a failed walk is never recorded.
    #[serde(default)]
    pub sizes: BTreeMap<String, MeasuredArchiveSize>,
    /// Archives the broker could not vouch for when last listed.
    #[serde(default)]
    pub unowned_sizes: BTreeMap<String, UnownedArchiveSize>,
    /// Archives whose size walk ran out of budget, with when: measured
    /// after the others next run, with what budget is left.
    #[serde(default)]
    pub size_deferred_at_ms: BTreeMap<String, i64>,
    /// Archives whose removal proof ran out of budget or failed, with
    /// when: later runs rotate past them and retry each, first and with a
    /// fresh budget, once its retry delay has passed.
    #[serde(default)]
    pub proof_deferred_at_ms: BTreeMap<String, i64>,
    /// The last archive an interrupted listing reached; the next listing
    /// resumes after it. `None` once a listing reaches every archive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listing_cursor: Option<String>,
    /// The pool-side archive directory last seen: while it is absent (an
    /// unmounted volume) and sizes under it are recorded, they are kept and
    /// the total is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool_root: Option<String>,
}

/// `repository`'s [`ArchiveBoundState`] (empty when none was recorded or
/// it cannot be read: the pass then measures from scratch).
pub fn archive_bound_state(host_state: &Path, repository: &str) -> ArchiveBoundState {
    fs::read(recovery_archive_sizes_path(host_state, repository))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Archive staging directories (`.partial`) the bound passes last listed, with
/// the size each was last measured at: being written, or left unfinished. Reads
/// the recorded states only.
pub fn unfinished_archive_staging(host_state: &Path) -> BTreeMap<PathBuf, Option<u64>> {
    recovery_archive_usage(host_state)
        .keys()
        .flat_map(|repository| archive_bound_state(host_state, repository).unowned_sizes)
        .map(|(path, size)| (PathBuf::from(path), size.bytes))
        .filter(|(path, _)| {
            path.file_name()
                .and_then(std::ffi::OsStr::to_str)
                .is_some_and(is_partial_archive_name)
        })
        .collect()
}

/// Record `repository`'s [`ArchiveBoundState`], written atomically.
pub fn record_archive_bound_state(
    host_state: &Path,
    repository: &str,
    state: &ArchiveBoundState,
) -> io::Result<()> {
    let path = recovery_archive_sizes_path(host_state, repository);
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    write_atomically(&path, &serde_json::to_vec(state).map_err(io::Error::other)?)
}

thread_local! {
    /// Entries visited by walks on this thread, so tests can prove a path
    /// never walks.
    pub(crate) static WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What a walk found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub bytes: u64,
    pub entries: u64,
    pub oldest_ms: u64,
    pub newest_ms: u64,
}

impl Usage {
    fn add(&mut self, metadata: &fs::Metadata) {
        self.entries += 1;
        self.bytes += allocated(metadata);
        let modified = mtime_ms(metadata);
        self.newest_ms = self.newest_ms.max(modified);
        self.oldest_ms = if self.oldest_ms == 0 {
            modified
        } else {
            self.oldest_ms.min(modified)
        };
    }
}

#[cfg(unix)]
pub(crate) fn allocated(metadata: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    metadata.blocks().saturating_mul(512)
}

#[cfg(not(unix))]
pub(crate) fn allocated(metadata: &fs::Metadata) -> u64 {
    metadata.len()
}

#[cfg(unix)]
pub(crate) fn device_of(path: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    fs::symlink_metadata(path)
        .ok()
        .map(|metadata| metadata.dev())
}

#[cfg(not(unix))]
pub(crate) fn device_of(_path: &Path) -> Option<u64> {
    Some(0)
}

#[cfg(unix)]
fn device(metadata: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    metadata.dev()
}

#[cfg(not(unix))]
fn device(_metadata: &fs::Metadata) -> u64 {
    0
}

/// Walk `pending` until it is empty (`true`) or `deadline` passes
/// (`false`, with `pending` and `usage` holding where it stopped). Never
/// follows a symbolic link and never enters another device than `root_device`.
/// `beat` is called at least every `beat_every` ([`BEAT_EVERY`] in the
/// worker).
pub fn walk_until(
    pending: &mut Vec<PathBuf>,
    usage: &mut Usage,
    root_device: u64,
    deadline: Instant,
    beat_every: Duration,
    beat: &mut dyn FnMut(),
) -> bool {
    let mut last_beat = Instant::now();
    while let Some(next) = pending.pop() {
        WALKS.with(|walks| walks.set(walks.get() + 1));
        if let Ok(metadata) = fs::symlink_metadata(&next)
            && device(&metadata) == root_device
        {
            usage.add(&metadata);
            if metadata.is_dir()
                && let Ok(entries) = fs::read_dir(&next)
            {
                pending.extend(entries.flatten().map(|entry| entry.path()));
            }
        }
        if last_beat.elapsed() >= beat_every {
            beat();
            last_beat = Instant::now();
        }
        if Instant::now() >= deadline && !pending.is_empty() {
            return false;
        }
    }
    true
}

/// Names in a directory (UTF-8 only; others are left alone and unmeasured).
pub(crate) fn read_names(path: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(path)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// Marks a name in a walk's `children_left` as a foreign entry under a
/// recovery-archive directory: walked so its bytes count into the class
/// total, never recorded as a child. A file name never holds a NUL.
const FOREIGN_CHILD: &str = "\u{0}foreign\u{0}";

/// The children of an evictable entry: `<group>/<name>` for two-level
/// classes, `<name>` otherwise. A recovery-archive directory's children are
/// only its archive-shaped entries ([`is_archive_shaped`]); the rest
/// ([`foreign_archive_entries`]) follow, marked with [`FOREIGN_CHILD`]: they
/// are measured, never recorded or evicted as archives.
fn child_names(class: Class, path: &Path) -> Vec<String> {
    if class == Class::RecoveryArchives {
        let foreign = foreign_archive_entries(path);
        for _ in &foreign {
            crate::phase_telemetry::add("storage_ledger_foreign_archive_entry", Duration::ZERO);
        }
        let mut names = Vec::new();
        for group in read_names(path) {
            let group_path = path.join(&group);
            if fs::symlink_metadata(&group_path).is_ok_and(|metadata| metadata.is_dir()) {
                names.extend(
                    read_names(&group_path)
                        .into_iter()
                        .filter(|name| {
                            !is_archive_marker_name(name)
                                && is_archive_shaped(&group_path.join(name), name)
                        })
                        .map(|name| format!("{group}/{name}")),
                );
            }
        }
        names.extend(
            foreign
                .into_iter()
                .map(|name| format!("{FOREIGN_CHILD}{name}")),
        );
        return names;
    }
    let mut names = Vec::new();
    for group in read_names(path) {
        let group_path = path.join(&group);
        // Gate caches are `<repository>/<key>`; the symbol index keeps
        // `v<schema>/<hash>.bin`, and each of those files is a child, or the
        // one versioned directory would always look in use.
        let grouped = class == Class::GateCache
            || (class == Class::SymbolIndex && is_schema_directory(&group));
        if !grouped {
            names.push(group);
        } else if fs::symlink_metadata(&group_path).is_ok_and(|metadata| metadata.is_dir()) {
            names.extend(
                read_names(&group_path)
                    .into_iter()
                    .filter(|name| !is_archive_marker_name(name))
                    .map(|name| format!("{group}/{name}")),
            );
        }
    }
    names
}

/// Whether `name` is the symbol index's schema directory (`v1`, `v2`, ...).
fn is_schema_directory(name: &str) -> bool {
    name.strip_prefix('v')
        .is_some_and(|digits| !digits.is_empty() && all(digits, |c| c.is_ascii_digit()))
}

/// Whether `name` is a keep or dismissal marker written beside an archive.
fn is_archive_marker_name(name: &str) -> bool {
    name.ends_with(KEEP_SUFFIX) || name.ends_with(DISMISS_SUFFIX)
}

/// Files and directories only a recovery archive writer puts in an archive
/// directory. A directory holding any of them is an archive, even with its
/// manifest deleted, replaced or damaged.
const ARCHIVE_PARTS: [&str; 8] = [
    "manifest.json",
    "commits.bundle",
    "staged.patch",
    "unstaged.patch",
    "README.md",
    "retirement.json",
    "untracked",
    "ignored",
];

/// Whether `<group>/<name>` under a recovery-archive directory has a
/// recovery archive's shape: a real directory holding any of
/// [`ARCHIVE_PARTS`] (a damaged archive without a readable manifest still
/// counts, and is never removable), or an archive still being written
/// ([`is_partial_archive_name`]). A stray file (`.DS_Store`) or a directory
/// with none of them (an old deploy rollout backup) is not.
pub(crate) fn is_archive_shaped(path: &Path, name: &str) -> bool {
    is_partial_archive_name(name)
        || (fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
            && ARCHIVE_PARTS
                .iter()
                .any(|part| fs::symlink_metadata(path.join(part)).is_ok()))
}

/// Entries under a recovery-archive directory that are not archives: plain
/// files or links at its top level and `<group>/<name>` entries without an
/// archive's shape ([`is_archive_shaped`]). Keep and dismissal markers are
/// not counted. They are excluded from the archive listing and accounting.
pub fn foreign_archive_entries(path: &Path) -> Vec<String> {
    let mut foreign = Vec::new();
    for group in read_names(path) {
        let group_path = path.join(&group);
        if !fs::symlink_metadata(&group_path).is_ok_and(|metadata| metadata.is_dir()) {
            foreign.push(group);
            continue;
        }
        for name in read_names(&group_path) {
            if !is_archive_marker_name(&name) && !is_archive_shaped(&group_path.join(&name), &name)
            {
                foreign.push(format!("{group}/{name}"));
            }
        }
    }
    foreign
}

/// What a recovery archive's manifest says about its age.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ArchiveMeta {
    pub created_ms: Option<u64>,
    pub min_retention_ms: Option<u64>,
    pub session_id: Option<i64>,
}

/// Read an archive manifest's creation time, minimum retention and session.
/// Age is only ever taken from here, never from file times.
pub(crate) fn archive_meta(path: &Path) -> ArchiveMeta {
    let manifest = path.join("manifest.json");
    let small = fs::metadata(&manifest).is_ok_and(|metadata| metadata.len() <= 32 * 1024 * 1024);
    let value: Option<serde_json::Value> = small
        .then(|| fs::read(&manifest).ok())
        .flatten()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let field = |name: &str| value.as_ref().and_then(|value| value.get(name)).cloned();
    // An implausible creation time is unknown: never expired by age.
    let now = now_ms();
    ArchiveMeta {
        created_ms: field("created_at_ms")
            .and_then(|value| value.as_u64())
            .filter(|created| {
                *created >= EARLIEST_MANIFEST_MS && *created <= now.saturating_add(MANIFEST_SKEW_MS)
            }),
        min_retention_ms: field("minimum_archive_retention_ms").and_then(|value| value.as_u64()),
        session_id: field("session_id").and_then(|value| value.as_i64()),
    }
}

/// Whether `name` is an archive still being written (a partial operation
/// archive, or a recovery archive's staging directory): never an archive,
/// never expired by age. Its writer, or the retirement lane's sweep, removes it.
pub fn is_partial_archive_name(name: &str) -> bool {
    name.starts_with(".partial-") || name.ends_with(".partial")
}

/// Suffix of the keep marker written beside an archive directory (outside
/// it, so the archive's own verified file set never changes).
pub const KEEP_SUFFIX: &str = ".aethyme-keep";

/// Suffix of the marker an owner writes beside an archive holding unlanded
/// work to let it expire by age (`storage keep-archive <id> --dismiss`).
pub const DISMISS_SUFFIX: &str = ".aethyme-dismissed";

/// The dismissal marker of the archive at `path`, beside it.
pub fn dismiss_marker(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(std::ffi::OsString::from)
        .unwrap_or_default();
    name.push(DISMISS_SUFFIX);
    path.with_file_name(name)
}

/// The keep marker of the archive at `path`: `<archive>.aethyme-keep` beside it.
pub fn keep_marker(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(std::ffi::OsString::from)
        .unwrap_or_default();
    name.push(KEEP_SUFFIX);
    path.with_file_name(name)
}

/// How long an archive's expiry is announced before it can be removed.
pub const ARCHIVE_NOTICE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The notice must be published in two passes at least this far apart.
pub const NOTICE_REPEAT: Duration = Duration::from_secs(24 * 60 * 60);

/// At most this many archives, or bytes, expire by age in one pass.
pub const AGE_EXPIRY_PER_PASS: usize = 50;

pub const AGE_EXPIRY_BYTES_PER_PASS: u64 = GIB;

/// An expiry announcement, as published to the summary `broker status`
/// reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    pub noticed_at_ms: u64,
    pub passes: u32,
    pub last_published_ms: u64,
}

impl Notice {
    pub fn new(now: u64) -> Self {
        Self {
            noticed_at_ms: now,
            passes: 1,
            last_published_ms: now,
        }
    }

    /// Record one more publication (counted once per [`NOTICE_REPEAT`]).
    pub fn publish(&mut self, now: u64) {
        let repeat = u64::try_from(NOTICE_REPEAT.as_millis()).unwrap_or(u64::MAX);
        if now.saturating_sub(self.last_published_ms) >= repeat {
            self.passes = self.passes.saturating_add(1);
            self.last_published_ms = now;
        }
    }

    /// Whether the notice ran its course: a week since first published, in
    /// at least two passes a day or more apart.
    pub fn served(&self, now: u64) -> bool {
        let week = u64::try_from(ARCHIVE_NOTICE.as_millis()).unwrap_or(u64::MAX);
        now.saturating_sub(self.noticed_at_ms) >= week && self.passes >= 2
    }
}

/// When an archive's age is up: its manifest creation time plus the larger
/// of `unlanded_archive_days` and its own minimum retention. `None` when
/// expiry is off, the archive is kept, or its manifest has no valid creation
/// time (never removed by age). Removal also needs a served [`Notice`].
pub fn archive_expiry(child: &Child, budgets: &Budgets) -> Option<u64> {
    if budgets.unlanded_archive_days == 0 || child.kept || is_partial_archive_name(&child.name) {
        return None;
    }
    let created = child.created_ms?;
    let age = budgets
        .unlanded_archive_days
        .saturating_mul(24 * 60 * 60 * 1000)
        .max(
            child
                .min_retention_ms
                .unwrap_or(crate::retention::MIN_RECOVERY_ARCHIVE_RETENTION_MS),
        );
    Some(created.saturating_add(age))
}

/// Whether an archive may be removed by age now.
pub fn archive_deletable(
    child: &Child,
    budgets: &Budgets,
    notice: Option<&Notice>,
    now: u64,
) -> bool {
    archive_expiry(child, budgets).is_some_and(|expires| now >= expires)
        && notice.is_some_and(|notice| notice.served(now))
}

/// The earliest plausible manifest time (2017-07-14), and how far ahead of
/// this clock a manifest time may be.
const EARLIEST_MANIFEST_MS: u64 = 1_500_000_000_000;

const MANIFEST_SKEW_MS: u64 = 24 * 60 * 60 * 1000;

/// Add top-level entries that appeared under the roots, drop those that
/// disappeared, and classify known entries again: an entry first seen by a
/// binary that did not know its name (an older one) was recorded as
/// unclassified, which is never measured, so it is measured afresh as what
/// it is.
pub fn discover(ledger: &mut Ledger) {
    reclassify(ledger);
    let mut seen = Vec::new();
    for root in &ledger.roots {
        let Some(device) = device_of(&root.path) else {
            continue;
        };
        for name in read_names(&root.path) {
            if name.starts_with(".aethyme-storage-evicting-") {
                continue;
            }
            seen.push((root.path.clone(), name.clone()));
            let known = ledger
                .items
                .iter()
                .any(|item| item.root == root.path && item.name == name);
            if !known {
                ledger.items.push(Item {
                    root: root.path.clone(),
                    root_kind: root.kind,
                    class: classify(root.kind, &name),
                    name,
                    device,
                    bytes: 0,
                    measured: false,
                    entries: 0,
                    oldest_ms: 0,
                    newest_ms: 0,
                    measured_at_ms: 0,
                    children: Vec::new(),
                    walk: None,
                    foreign_bytes: 0,
                });
            }
        }
    }
    ledger.items.retain(|item| {
        seen.iter()
            .any(|(root, name)| *root == item.root && *name == item.name)
    });
}

/// Give every known item the class [`classify`] gives its name now; an item
/// whose class changed is reset to unmeasured (counter
/// `storage_ledger_reclassified`). Returns how many changed.
pub fn reclassify(ledger: &mut Ledger) -> usize {
    let mut changed = 0;
    for item in &mut ledger.items {
        let class = classify(item.root_kind, &item.name);
        if class == item.class {
            continue;
        }
        crate::phase_telemetry::add("storage_ledger_reclassified", Duration::ZERO);
        changed += 1;
        item.class = class;
        item.bytes = 0;
        item.measured = false;
        item.entries = 0;
        item.oldest_ms = 0;
        item.newest_ms = 0;
        item.measured_at_ms = 0;
        item.children.clear();
        item.walk = None;
    }
    changed
}

/// Measure (or count) one item until `deadline`; `true` when it finished.
pub fn measure_item(item: &mut Item, deadline: Instant, beat: &mut dyn FnMut()) -> bool {
    let path = item.path();
    // A symbolic link entry is never walked, removed or counted into.
    let Ok(top) = fs::symlink_metadata(&path) else {
        return true;
    };
    if top.file_type().is_symlink() {
        item.measured = false;
        item.measured_at_ms = now_ms();
        return true;
    }
    if let Policy::ReportOnly(_) = entry_policy(item.class, &item.name) {
        // Counted from its directory entries only, never walked.
        item.entries = fs::read_dir(&path)
            .map(|entries| {
                entries
                    .take(usize::try_from(COUNT_LIMIT).unwrap_or(usize::MAX))
                    .count() as u64
            })
            .unwrap_or(1);
        item.measured = false;
        item.measured_at_ms = now_ms();
        return true;
    }
    let root_device = device(&top);
    let child_level = !matches!(
        entry_policy(item.class, &item.name),
        Policy::ExpireEntry { .. }
    );
    let mut walk = item.walk.take().unwrap_or_else(|| {
        if child_level {
            Walk {
                children_left: child_names(item.class, &path).into_iter().rev().collect(),
                ..Walk::default()
            }
        } else {
            Walk {
                current: Some(String::new()),
                pending: vec![path.clone()],
                ..Walk::default()
            }
        }
    });
    loop {
        if walk.current.is_none() {
            let Some(next) = walk.children_left.pop() else {
                break;
            };
            let target = next.strip_prefix(FOREIGN_CHILD).unwrap_or(&next);
            walk.pending = vec![path.join(target)];
            walk.usage = Usage::default();
            walk.current = Some(next);
        }
        if !walk_until(
            &mut walk.pending,
            &mut walk.usage,
            root_device,
            deadline,
            BEAT_EVERY,
            beat,
        ) {
            item.walk = Some(walk);
            return false;
        }
        let name = walk.current.take().unwrap_or_default();
        if name.starts_with(FOREIGN_CHILD) {
            walk.foreign_bytes = walk.foreign_bytes.saturating_add(walk.usage.bytes);
        } else if child_level {
            let child_path = path.join(&name);
            walk.done
                .push(child_record(item.class, &child_path, name, &walk.usage));
        } else {
            item.bytes = walk.usage.bytes;
            item.entries = walk.usage.entries;
            item.oldest_ms = walk.usage.oldest_ms;
            item.newest_ms = walk.usage.newest_ms;
        }
        if Instant::now() >= deadline && !walk.children_left.is_empty() {
            item.walk = Some(walk);
            return false;
        }
    }
    if child_level {
        item.children = walk.done;
        item.foreign_bytes = walk.foreign_bytes;
        set_child_totals(item);
    }
    item.measured = true;
    item.measured_at_ms = now_ms();
    true
}

/// One child's record once its walk finished with `usage`.
fn child_record(class: Class, child_path: &Path, name: String, usage: &Usage) -> Child {
    let ctime = fs::symlink_metadata(child_path).map_or(0, |metadata| ctime_ms(&metadata));
    let meta = if class == Class::RecoveryArchives {
        archive_meta(child_path)
    } else {
        ArchiveMeta::default()
    };
    let kept = class == Class::RecoveryArchives && keep_marker(child_path).exists();
    Child {
        name,
        bytes: usage.bytes,
        newest_ms: usage.newest_ms,
        ctime_ms: ctime,
        created_ms: meta.created_ms,
        min_retention_ms: meta.min_retention_ms,
        session_id: meta.session_id,
        kept,
    }
}

/// An item evicted child by child: its totals from its children, plus the
/// foreign entries beside them (recovery archives).
pub(crate) fn set_child_totals(item: &mut Item) {
    item.bytes = item
        .children
        .iter()
        .map(|child| child.bytes)
        .sum::<u64>()
        .saturating_add(item.foreign_bytes);
    item.entries = item.children.len() as u64;
    item.newest_ms = item
        .children
        .iter()
        .map(|child| child.newest_ms)
        .max()
        .unwrap_or(0);
    item.oldest_ms = item
        .children
        .iter()
        .map(|child| child.newest_ms)
        .filter(|ms| *ms > 0)
        .min()
        .unwrap_or(0);
}

/// Measure one child of `item` now, whole (no deadline): what a full walk
/// of the item would record for it. `None` when it is missing or is a link.
pub(crate) fn measure_child(item: &Item, name: &str, beat: &mut dyn FnMut()) -> Option<Child> {
    let child_path = item.path().join(name);
    let top = fs::symlink_metadata(item.path()).ok()?;
    let child = fs::symlink_metadata(&child_path).ok()?;
    if child.file_type().is_symlink() || !child.is_dir() {
        return None;
    }
    let mut pending = vec![child_path.clone()];
    let mut usage = Usage::default();
    // A far deadline: the walk always finishes.
    let deadline = Instant::now() + DAY;
    walk_until(
        &mut pending,
        &mut usage,
        device(&top),
        deadline,
        BEAT_EVERY,
        beat,
    );
    Some(child_record(
        item.class,
        &child_path,
        name.to_string(),
        &usage,
    ))
}

/// Measure entries round robin until `budget` elapses: dirty (noted by a
/// producer) and never-measured entries first, then unfinished walks.
pub fn measure_some(
    ledger: &mut Ledger,
    budget: Duration,
    dirty: &[(PathBuf, String)],
    beat: &mut dyn FnMut(),
) -> (Vec<String>, Vec<String>) {
    let deadline = Instant::now() + budget;
    let mut measured = Vec::new();
    let mut resumable = Vec::new();
    let count = ledger.items.len();
    if count == 0 {
        return (measured, resumable);
    }
    let mut order: Vec<usize> = (0..count)
        .filter(|index| {
            let item = &ledger.items[*index];
            dirty
                .iter()
                .any(|(root, name)| *root == item.root && *name == item.name)
        })
        .collect();
    order.extend((0..count).filter(|index| ledger.items[*index].measured_at_ms == 0));
    order.extend((0..count).filter(|index| ledger.items[*index].walk.is_some()));
    order.extend((0..count).map(|offset| (ledger.cursor + offset) % count));
    let mut done = std::collections::BTreeSet::new();
    for index in order {
        if Instant::now() >= deadline {
            break;
        }
        if !done.insert(index) {
            continue;
        }
        let item = &mut ledger.items[index];
        let label = format!("{}:{}", root_kind_name(item.root_kind), item.name);
        if measure_item(item, deadline, beat) {
            measured.push(label);
        } else {
            resumable.push(label);
        }
        ledger.cursor = (index + 1) % count;
    }
    (measured, resumable)
}

/// A producer's note that it wrote `relative` under the root of `kind`
/// (cheap: one small file; the worker re-measures it first).
pub fn note_written(host_state: &Path, kind: RootKind, relative: &str) {
    if !check::enabled(host_state) {
        return;
    }
    let directory = host_state.join(DIRTY_DIRECTORY);
    let name = format!(
        "{:x}.json",
        <sha2::Sha256 as sha2::Digest>::digest(format!("{kind:?}:{relative}").as_bytes())
    );
    let written = fs::create_dir_all(&directory).and_then(|()| {
        serde_json::to_vec(&serde_json::json!({"kind": kind, "relative": relative}))
            .map_err(io::Error::other)
            .and_then(|bytes| write_atomically(&directory.join(name), &bytes))
    });
    crate::warn_unrecorded("note a storage write", written);
}

/// Take the producers' notes: `(root path, top-level entry name)` to
/// re-measure first.
pub(crate) fn take_dirty(host_state: &Path, roots: &[Root]) -> Vec<(PathBuf, String)> {
    let directory = host_state.join(DIRTY_DIRECTORY);
    let mut dirty = Vec::new();
    for name in read_names(&directory) {
        let path = directory.join(&name);
        let note: Option<serde_json::Value> = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        crate::warn_unrecorded("consume a storage write note", fs::remove_file(&path));
        let Some(note) = note else {
            continue;
        };
        let kind: Option<RootKind> = note
            .get("kind")
            .cloned()
            .and_then(|kind| serde_json::from_value(kind).ok());
        let top = note
            .get("relative")
            .and_then(serde_json::Value::as_str)
            .and_then(|relative| relative.split('/').next())
            .map(str::to_string);
        if let (Some(kind), Some(top)) = (kind, top) {
            for root in roots.iter().filter(|root| root.kind == kind) {
                dirty.push((root.path.clone(), top.clone()));
            }
        }
    }
    dirty
}

/// A gate cache entry's size from the ledger when measured within `fresh`,
/// for `gc plan`; read once per process.
pub(crate) fn fresh_gate_cache_size(path: &Path, fresh: Duration) -> Option<(u64, i64)> {
    static LEDGER: std::sync::OnceLock<Option<Ledger>> = std::sync::OnceLock::new();
    let ledger = LEDGER
        .get_or_init(|| {
            let host_state = crate::host_state::default_host_state_dir()?;
            check::enabled(&host_state).then(|| Ledger::load(&host_state))
        })
        .as_ref()?;
    let now = now_ms();
    for item in ledger
        .items
        .iter()
        .filter(|item| item.class == Class::GateCache && item.measured)
    {
        if now.saturating_sub(item.measured_at_ms)
            > u64::try_from(fresh.as_millis()).unwrap_or(u64::MAX)
        {
            continue;
        }
        let base = item.path();
        if let Ok(relative) = path.strip_prefix(&base)
            && let Some(child) = item
                .children
                .iter()
                .find(|child| Path::new(&child.name) == relative)
        {
            return Some((
                child.bytes,
                i64::try_from(item.measured_at_ms).unwrap_or(i64::MAX),
            ));
        }
    }
    None
}

impl crate::Broker {
    /// `broker status` advice from the storage ledger. Also registers this
    /// repository's configured worktree root (an exact path from its own
    /// configuration, never a guess) and its gate cache budget. Cheap: one
    /// small file read and a statvfs per root.
    pub(crate) fn storage_ledger_advice(&self) -> Vec<crate::StatusAdvice> {
        let Some(host_state) = self.storage_context().host_state_dir.clone() else {
            return Vec::new();
        };
        if !host_state.is_dir() || !check::enabled(&host_state) {
            return Vec::new();
        }
        let gate_storage = self.storage_context().gate_storage_locations();
        if let Some(location) = crate::gate_cache_gc::location_in(self.main_root(), &gate_storage)
            && let Ok(policy) = crate::retention::load_retention_policy(self.main_root())
        {
            check::register_gate_budget(
                &host_state,
                &location.repository_key,
                policy.gate_cache_bytes_budget,
            );
        }
        if let Ok(plan) = self.worktree_root_plan()
            && let Some(root) = plan.preferred_root
            && !root.starts_with(self.main_root())
        {
            check::register_root(
                &host_state,
                &root,
                RootKind::WorktreeRoot,
                Some(self.main_root()),
            );
        }
        cli::status_advice(&host_state)
    }
}
