//! The "related" block of `broker push`: tests, importers and docs of the
//! files the pushed commits changed, read from the import map of the default
//! branch and corrected for the pushed HEAD.
//!
//! The map describes main at commit G. The push is at H. Files that differ
//! between G and H (at most [`OVERLAY_CAP`]) are re-read from Git objects and
//! the map is patched, so the answer is exact for H, not merely about main.
//! Past the cap, or when a `tsconfig`/`package.json`/Python root marker
//! changed (every file resolves differently then), the answer comes from G
//! alone and says so.
//!
//! The block is advisory: it runs under a [`DEADLINE`], on its own thread, and
//! any failure, timeout or missing map omits it. The push never fails or waits
//! longer because of it.

use crate::main_graph::parse_oid;
use crate::main_graph::{self, CatFile, LoadedMainGraph, git_in};
use crate::phase_telemetry;
use aethyme_graph_indexer::import_map::{
    BlobReader, BuildOptions, TreeChange, is_signed_manifest, overlay_import_map,
};
use aethyme_graph_storage::main_graph::{
    EdgeKind, FileClass, ImportMap, Lang, MAX_RELATED_PER_LIST, MainGraph, ScopeWide, reached_rank,
    reason_rank,
};
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

mod compute;
mod entry;
mod gather;
mod git_reads;
mod importers;
mod overlay;
mod query;
mod raw_changes;
mod render;
mod shrink;
mod sizes;
#[cfg(test)]
mod tests;
mod weights;
mod wording;

use compute::compute;
pub use entry::for_push;
pub use entry::for_push_with;
pub use entry::try_for_push;
use gather::gather;
pub(crate) use git_reads::diff_name_status;
pub(crate) use git_reads::merge_base;
pub(crate) use git_reads::tree_oids;
use importers::deleted_importers;
use importers::still_importers;
pub(crate) use overlay::overlay_to_head;
use overlay::overlay_to_head_with;
use query::query;
pub(crate) use raw_changes::diff_raw;
use render::render;
use shrink::shrink_json;
pub(crate) use sizes::blob_sizes;
use wording::list;
use wording::plural;
use wording::short;
use wording::tier_name;

/// The block is dropped if it is not ready by then.
pub const DEADLINE: Duration = Duration::from_millis(250);

/// Files that may differ between the map's commit and the pushed HEAD before
/// the overlay is skipped.
pub const OVERLAY_CAP: usize = 400;

/// Lines of the human block, header and footer included.
pub const MAX_LINES: usize = 10;

/// Bytes of the `related` JSON field.
pub const MAX_JSON_BYTES: usize = 8 * 1024;

/// Changed files with their own entry in the JSON.
const MAX_CHANGED: usize = 20;

/// Changed files examined at all; a larger change is `truncated`.
const MAX_EXAMINED: usize = 500;

const PATHS_PER_LIST: usize = 8;

const TESTS_UNION: usize = 25;

const UNSUPPORTED_LISTED: usize = 8;

/// What the push prints and reports.
#[derive(Debug, Clone)]
pub struct RelatedBlock {
    /// The `related` field of the push report; at most [`MAX_JSON_BYTES`].
    pub json: serde_json::Value,
    /// The human block; at most [`MAX_LINES`] lines, already indented.
    pub lines: Vec<String>,
    /// Every related test, nearest first (import-reached, then data readers,
    /// then two-hop data), at most 1,000.
    pub tests: Vec<String>,
    /// How each of `tests` was reached: `import`, `data` or `data_2hop`.
    pub tests_reached: Vec<&'static str>,
    /// Milliseconds per step, in order (also recorded as spans).
    pub steps: Vec<(&'static str, f64)>,
}

/// Time spent per step; shared with the worker so a timeout still reports
/// how far it got.
#[derive(Debug, Default)]
struct Timings {
    steps: Vec<(&'static str, Duration)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Change {
    Modified,
    Added,
    Deleted,
    Renamed { from: String },
}

#[derive(Debug, Clone, Default)]
struct FileResult {
    path: String,
    change: Option<&'static str>,
    from: Option<String>,
    importers: Vec<String>,
    tests: Vec<String>,
    /// Tests before the per-list cap, and importers likewise.
    tests_total: usize,
    importers_total: usize,
    /// Import distance of each entry of `tests`.
    /// `tier * 8 + import distance` of each entry of `tests`; tier 0 is
    /// import-reached, 1 a direct data reader, 2 two hops through one.
    test_ranks: Vec<u8>,
    scope_wide: Option<ScopeWide>,
    tests_in_diff: Vec<String>,
    docs: Vec<String>,
    through_barrel: usize,
    still_imported_by: Vec<String>,
    /// Files that name the deleted data file in a string literal.
    still_read_by: Vec<String>,
}

struct Computed {
    block: Option<RelatedBlock>,
    /// The `push_related` attachment; recorded by the caller, once, so a
    /// worker that outlives its deadline cannot overwrite the timeout.
    attachment: serde_json::Value,
}

/// What [`compute`] reads before it can answer.
struct Gathered {
    loaded: LoadedMainGraph,
    /// The agent's own change, against the fetched default branch.
    changed: Vec<(String, Change)>,
    /// What differs between the map's commit and the pushed HEAD.
    raw: Vec<RawChange>,
    /// Git readers started while the rest was read, for the overlay.
    readers: Option<OverlayReaders>,
}

/// Git readers an overlay needs: the object reader and the size probe. Started
/// before the diff that decides whether they are used, so their start-up is
/// not on the critical path.
pub(crate) struct OverlayReaders {
    reader: CatFile,
    probe: SizeProbe,
}

// --- git ---------------------------------------------------------------

/// One path that differs between two trees.
#[derive(Debug, Clone)]
pub(crate) struct RawChange {
    pub(crate) path: String,
    pub(crate) status: char,
    pub(crate) mode: String,
    pub(crate) oid: [u8; 20],
}

/// A started `git cat-file --batch-check=%(objectsize)`, waiting for its oids.
struct SizeProbe {
    child: Option<std::process::Child>,
}

// --- the query ---------------------------------------------------------

struct Queried {
    results: Vec<FileResult>,
    unsupported: Vec<String>,
    examined_all: bool,
    /// Nearest first, at most [`MAX_RELATED_PER_LIST`].
    tests_union: Vec<String>,
    /// How each of `tests_union` was reached.
    tests_union_reached: Vec<&'static str>,
    /// Distinct related tests per tier before the cap: import, data, data_2hop.
    tests_union_tiers: [usize; 3],
    /// Distinct related tests before that cap.
    tests_union_total: usize,
    scope_wide: Vec<ScopeWide>,
}

// --- rendering ---------------------------------------------------------
