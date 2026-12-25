//! Where recovery archives and gate caches are written: in host state and the
//! host cache (the default), or on an adopted storage root on another volume.
//!
//! The owner chooses in `<host state>/storage.toml`, beside `[budget]`:
//!
//! ```toml
//! [placement]
//! recovery_archives = "storage"   # "host" (default) or "storage"
//! gate_caches = "storage"         # "host" (default) or "storage"
//! storage_root = "/path/to/root"  # optional: needed only when several
//!                                 # roots were adopted
//! ```
//!
//! Only an adopted root qualifies ([`qualify`]): a real directory (not a
//! symbolic link) carrying the [`STORAGE_ROOT_MARKER`], both owned by this
//! user, on a local file system, on a volume that is mounted. When it does
//! not, everything is written in host state and the host cache as before and
//! the reason is counted (`storage_placement_fallback_<reason>`); a missing
//! volume never fails a cleanup.
//!
//! On a storage root, the layout mirrors host state and the host cache:
//! `<root>/recovery-archives/<repository key>/<archive>` and
//! `<root>/gates/<repository key>/<cache key>`, so the storage worker
//! inventories, expires, floors and lists them exactly as it does in host
//! state, and an archive keeps its id (`<repository key>/<archive>`).
//!
//! Readers find archives in every location whatever the setting: the
//! broker's archive roots include `<root>/recovery-archives/<key>` for every
//! storage root that ever received archives ([`ARCHIVE_STORAGE_ROOTS_FILE`],
//! written before the first archive lands there) and every adopted one.
//!
//! Migration ([`migrate_archives`]): while recovery archives are placed on a
//! storage root, each storage worker pass moves archives already in host
//! state there, oldest name first from a persisted cursor. Never a partial
//! archive (being written), never one without a manifest, and never while
//! its repository's lifecycle lock is held or awaited (a restore or
//! retirement in progress). Same volume: one rename. Another volume: copied
//! into a `.partial` staging directory beside the destination, the files by
//! [`COPY_THREADS`] threads, each file hashed (SHA-256) as it is read and
//! handed to the device (`fsync`) once written, every directory too; then
//! the copy is read back and compared entry by entry (type, size, SHA-256)
//! with what was read, the source is listed again to prove it did not change
//! while copied, the copy is renamed into place, and one device flush
//! (macOS `F_FULLFSYNC`, which empties the device's whole write cache) makes
//! all of it durable. Only then is the source renamed aside and deleted. A
//! crash leaves either the source intact (the staging is removed on the next
//! attempt) or two identical copies (the next attempt proves them identical
//! and removes the source). Keep and dismissal markers are copied before the
//! archive and removed from the source after it.
//!
//! The pace follows foreground work ([`migration_lane`]): while no
//! foreground run (a dependency install, a gate) writes to either volume and
//! memory is not critical, the migration runs at an ordinary process's disk
//! priority, unpaced, for up to [`MIGRATION_BACKLOG_BUDGET`] per pass; as
//! soon as one does, it drops back to the throttled disk policy, the pace and
//! [`MIGRATION_BUDGET`] from the start of the pass.
//!
//! Gate caches are a cache: a host gate cache is never moved or reused once
//! the placement is on a storage root; the worker evicts it
//! ([`evict_superseded_host_gate_caches`]) under its exclusive lease, so a
//! gate still running on it keeps it.

use super::evict::{self, Candidate, Reason};
use super::{BUDGET_FILE, Class, Item, Ledger, RootKind, STORAGE_ROOT_MARKER, write_atomically};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod archive_roots;
mod data_kinds;
mod file_copy;
mod gate_cache_removal;
mod location;
mod migrate_removal;
mod migration_accounting;
mod migration_deadlines;
mod migration_hooks;
mod migration_lane;
mod migration_sources;
mod migration_state;
mod placement_pass;
mod qualification_checks;
mod report;
mod resolved;
mod selection;
mod source_removal;
#[cfg(test)]
mod tests;
mod tree_copy;
mod tree_reading;
mod tree_stamps;

use archive_roots::recorded_archive_storage_roots;
pub use archive_roots::{archive_storage_roots, note_archive_root, record_archive_storage_root};
pub use data_kinds::{Data, Fallback};
use file_copy::{copy_file, flush_device, submit, tree_entries};
pub use gate_cache_removal::evict_superseded_host_gate_caches;
pub use location::{Location, Placement};
pub use migrate_removal::migrate_archives;
#[cfg(test)]
use migrate_removal::migrate_one;
pub(crate) use migration_accounting::account_moved_archives;
pub use migration_deadlines::{MigrationDeadlines, migration_io_switch};
use migration_hooks::{Moved, crashed_for_test, force_copy};
pub use migration_lane::{MigrationLane, migration_lane};
use migration_sources::{ensure_private_directory, host_archive_ids, resume_index, sync_directory};
pub use migration_state::MigrationState;
pub use placement_pass::run;
pub use qualification_checks::qualify;
pub use report::{PlacementReport, status};
pub use resolved::Resolved;
pub use selection::{resolve, resolve_with, select_storage_root};
use source_removal::{remove_source, remove_source_markers};
use tree_copy::{copy_markers, copy_tree, manifest_repository, source_unchanged};
use tree_reading::{for_each_file, hash_file, list_tree};
#[cfg(unix)]
use tree_stamps::stamp;
use tree_stamps::{Entry, Listed, Listing, Stamp};

/// Recovery archives' directory in host state and on a storage root.
pub const RECOVERY_ARCHIVE_DIRECTORY: &str = "recovery-archives";

/// Gate caches' directory in the host cache and on a storage root.
pub const GATE_CACHE_DIRECTORY: &str = "gates";

/// Storage roots that received recovery archives
/// (`<host state>/storage-archive-roots.json`): while one is unreachable, a
/// decision that deletes when it finds no archive cannot be made.
pub const ARCHIVE_STORAGE_ROOTS_FILE: &str = "storage-archive-roots.json";

/// The lock serializing writers of [`ARCHIVE_STORAGE_ROOTS_FILE`].
pub const ARCHIVE_STORAGE_ROOTS_LOCK_FILE: &str = "storage-archive-roots.lock";

/// The migration's cursor and counters (`<host state>/storage-placement.json`).
pub const MIGRATION_STATE_FILE: &str = "storage-placement.json";

/// The longest one pass spends moving archives while foreground work runs
/// (the throttled lane).
pub const MIGRATION_BUDGET: Duration = Duration::from_secs(60);

/// The longest one pass spends moving archives while no foreground work
/// runs (the ordinary lane): long enough to move a backlog of thousands of
/// archives in one pass instead of 60 s every pass.
pub const MIGRATION_BACKLOG_BUDGET: Duration = Duration::from_secs(20 * 60);

/// A copy that started within the budget may run this much past it: a copy
/// stopped half way is thrown away, so one large archive would never move.
pub const MIGRATION_GRACE: Duration = Duration::from_secs(120);

/// The most archives one pass moves in the throttled lane.
pub const MIGRATIONS_PER_PASS: usize = 500;

/// The most archives one pass moves in the ordinary lane.
pub const MIGRATIONS_PER_ORDINARY_PASS: usize = 10_000;

/// Threads copying, or hashing, one archive's files: archives are mostly
/// small files, where each file's open, write and sync latency, not
/// bandwidth, bounds a single thread.
pub const COPY_THREADS: usize = 4;

/// How often the lane (foreground work, memory pressure) is read again.
const LANE_RESAMPLE: Duration = Duration::from_secs(1);

/// The read buffer of one copy or hash thread.
const COPY_BUFFER: usize = 1 << 17;

/// The longest one pass spends evicting superseded host gate caches.
pub const GATE_EVICTION_BUDGET: Duration = Duration::from_secs(30);

/// Staging directory of a copy across volumes: `<prefix><archive>.partial`,
/// a partial name every reader skips.
const MIGRATING_PREFIX: &str = ".aethyme-migrating-";

/// Reasons named one by one in the pass report, at most.
const NAMED_REASONS: usize = 20;

#[cfg(not(unix))]
fn owned_by_this_user(_metadata: &fs::Metadata) -> bool {
    true
}

#[cfg(test)]
thread_local! {
    /// Tests: treat every file system as local or not.
    static LOCAL_FOR_TEST: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// Tests: stop a move at `after_copy` (copied, not yet in place) or
    /// `after_place` (in place, source not yet removed), as a crash would.
    pub(crate) static CRASH_FOR_TEST: std::cell::Cell<Option<&'static str>> =
        const { std::cell::Cell::new(None) };
    /// Tests: copy even when source and destination share a volume.
    pub(crate) static FORCE_COPY_FOR_TEST: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
    /// Tests: fail this many device flushes.
    pub(crate) static FLUSH_FAILURES_FOR_TEST: std::cell::Cell<u32> =
        const { std::cell::Cell::new(0) };
}

#[cfg(not(unix))]
fn stamp(metadata: &fs::Metadata) -> Stamp {
    let modified_ns = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos() as i128);
    Stamp {
        bytes: metadata.len(),
        modified_ns,
        changed_ns: 0,
        inode: 0,
    }
}

#[cfg(test)]
pub(crate) fn set_local_for_test(local: Option<bool>) {
    LOCAL_FOR_TEST.with(|cell| cell.set(local));
}
