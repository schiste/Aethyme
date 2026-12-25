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

#[cfg(unix)]
pub(crate) use allocation::allocated;
#[cfg(not(unix))]
pub(crate) use allocation::allocated;
pub use archive_bound::ArchiveBoundState;
pub use archive_bound::archive_bound_state;
pub use archive_bound::record_archive_bound_state;
pub use archive_bound::unfinished_archive_staging;
pub use archive_sizes::MeasuredArchiveSize;
pub use archive_sizes::UNOWNED_SIZE_FRESH_MS;
pub use archive_sizes::UnownedArchiveSize;
use archive_sizes::recovery_archive_sizes_path;
pub(crate) use atomic_write::write_atomically;
pub use budgets::Budgets;
pub use checkout_counts::CHECKOUTS_DIRECTORY;
pub use checkout_counts::CheckoutCounts;
pub use checkout_counts::checkout_counts;
pub use checkout_counts::record_checkout_counts;
use checkout_counts::repository_records;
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
#[cfg(unix)]
use devices::device;
#[cfg(not(unix))]
use devices::device;
#[cfg(unix)]
pub(crate) use devices::device_of;
#[cfg(not(unix))]
pub(crate) use devices::device_of;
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
pub use recovery_archive_usage::ArchiveLocationUsage;
pub use recovery_archive_usage::RECOVERY_ARCHIVE_USAGE_DIRECTORY;
pub use recovery_archive_usage::RecoveryArchiveUsage;
pub use recovery_archive_usage::record_recovery_archive_usage;
pub use recovery_archive_usage::recovery_archive_usage;
pub use report_types::ArchiveTelemetry;
pub use report_types::ClassTelemetry;
pub use report_types::PassReport;
pub use report_types::Volume;
use serde::{Deserialize, Serialize};
pub use session_scratch_usage::COMMAND_TEMP_BACKLOG_ADVICE_BYTES;
pub use session_scratch_usage::COMMAND_TEMP_BACKLOG_ADVICE_RUNS;
pub use session_scratch_usage::SESSION_SCRATCH_ADVICE_BYTES;
pub use session_scratch_usage::SESSION_SCRATCH_ADVICE_ONE_BYTES;
pub use session_scratch_usage::SESSION_SCRATCH_DIRECTORY;
pub use session_scratch_usage::SessionScratchUsage;
pub use session_scratch_usage::record_session_scratch_usage;
pub use session_scratch_usage::session_scratch_usage;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use usage_walk::FOREIGN_CHILD;
pub use usage_walk::Usage;
pub(crate) use usage_walk::read_names;
pub use usage_walk::walk_until;

mod advice;
mod allocation;
mod archive_bound;
mod archive_expiry_checks;
pub mod archive_floor;
mod archive_meta;
mod archive_notice;
mod archive_shape_checks;
mod archive_sizes;
pub mod artifact_age;
mod atomic_write;
mod budget_limits;
mod budgets;
pub mod check;
mod checkout_counts;
mod child_listing;
mod classes;
mod classification;
pub mod cli;
mod clock;
mod devices;
mod discovery;
pub mod evict;
pub mod gate_prune;
pub mod gone_prune;
#[cfg(test)]
mod gone_prune_tests;
pub mod host_temp;
pub mod landing;
mod measurement;
mod measurement_pass;
mod over_budget;
mod persistence;
pub mod placement;
mod policies;
mod records;
mod recovery_archive_usage;
mod report_types;
mod session_scratch_usage;
#[cfg(test)]
mod tests;
mod usage_walk;

pub use archive_expiry_checks::AGE_EXPIRY_BYTES_PER_PASS;
pub use archive_expiry_checks::AGE_EXPIRY_PER_PASS;
use archive_expiry_checks::EARLIEST_MANIFEST_MS;
use archive_expiry_checks::MANIFEST_SKEW_MS;
pub use archive_expiry_checks::archive_deletable;
pub use archive_expiry_checks::archive_expiry;
pub use archive_meta::ArchiveMeta;
pub use archive_meta::DISMISS_SUFFIX;
pub use archive_meta::KEEP_SUFFIX;
pub(crate) use archive_meta::archive_meta;
pub use archive_meta::dismiss_marker;
pub use archive_meta::keep_marker;
pub use archive_notice::ARCHIVE_NOTICE;
pub use archive_notice::NOTICE_REPEAT;
pub use archive_notice::Notice;
pub use archive_shape_checks::foreign_archive_entries;
use archive_shape_checks::is_archive_marker_name;
pub(crate) use archive_shape_checks::is_archive_shaped;
pub use archive_shape_checks::is_partial_archive_name;
use child_listing::child_names;
pub use discovery::discover;
pub use discovery::reclassify;
pub(crate) use measurement::measure_child;
pub use measurement::measure_item;
pub(crate) use measurement::set_child_totals;
pub(crate) use measurement_pass::fresh_gate_cache_size;
pub use measurement_pass::measure_some;
pub use measurement_pass::note_written;
pub(crate) use measurement_pass::take_dirty;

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

thread_local! {
    /// Entries visited by walks on this thread, so tests can prove a path
    /// never walks.
    pub(crate) static WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
