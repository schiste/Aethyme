//! The main-branch import/test/doc map: planning, the builder lane, and the
//! read API behind `aethyme graph related`.
//!
//! The map describes the commit at the default branch's tracking ref, read
//! from Git objects only. It is built by a detached lane process
//! (`aethyme broker advanced main-graph build`) that the per-repository
//! PR-watch tick requests when the tracking ref moved. The lane takes one
//! unit of the host-wide `aethyme-host-build` pool, waits at most five
//! seconds for it and otherwise skips, runs at reduced CPU priority (idle disk
//! priority too on Linux), rebuilds at most every ten minutes, and never
//! touches `CURRENT` unless the new
//! generation is complete: readers always get the last good build.
//!
//! The format and the atomic generation swap live in
//! `aethyme_graph_storage::main_graph`; extraction and resolution in
//! `aethyme_graph_indexer::import_map`. Phase 2 (push-time corrections) builds
//! on [`load_main_graph`], [`label`] and
//! `aethyme_graph_indexer::import_map::build_import_map`, which accepts the
//! stored map as `previous` to overlay a different tree.

use crate::git::GitRepo;
use crate::phase_telemetry;
use aethyme_graph_indexer::import_map::{
    BlobReader, BuildOptions, BuildStats, TreeEntry, build_import_map,
};
use aethyme_graph_storage::main_graph::{
    ImportMap, MAIN_GRAPH_SCHEMA_VERSION, MainGraph, MainGraphMeta, Related, main_graph_root,
    publish_generation,
};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

mod attempts;
mod building;
mod capacity;
mod cat_file;
mod generation;
mod git_commands;
mod lane;
mod loading;
mod locating;
mod paths;
mod planning;
mod related;
mod reports;
mod state;
mod status_report;
#[cfg(test)]
mod tests;
mod tracked;
mod tree_snapshot;

use attempts::engine_version;
use attempts::record_attempt;
use attempts::record_build_phases;
pub use building::build;
#[cfg(test)]
use building::build_with;
use capacity::acquire_capacity;
use capacity::release_capacity;
use generation::build_generation;
use git_commands::changed_file_count;
pub(crate) use git_commands::git_in;
use git_commands::hex_oid;
pub(crate) use git_commands::parse_oid;
pub use lane::request_build;
pub use loading::label;
pub use loading::load_for;
pub use loading::load_main_graph;
pub use locating::locate;
pub use locating::locate_in;
pub use paths::printable_path;
use paths::repo_relative;
pub use planning::plan;
pub use related::related_report;
use reports::millis;
use reports::ms_i64;
use state::load_state;
use state::save_state;
pub use status_report::status;
pub(crate) use tracked::commits_behind;
pub(crate) use tracked::tracking;
pub(crate) use tree_snapshot::snapshot;

/// A repository's map is rebuilt at most this often.
pub const MIN_REBUILD_INTERVAL: Duration = Duration::from_secs(10 * 60);

/// Incremental builds chained before a full one.
pub const MAX_INCREMENTAL_CHAIN: u32 = 500;

/// A full build at least this often, whatever the chain.
pub const FULL_REBUILD_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// A map further than this many files behind the tracking ref rebuilds at
/// once, ignoring the throttle.
pub const OVERLAY_CAP: usize = 400;

/// A lane is not requested again while an earlier request is this recent.
const REQUEST_SPACING: Duration = Duration::from_secs(60);

const BASE_BACKOFF: Duration = Duration::from_secs(60);

const MAX_BACKOFF: Duration = Duration::from_secs(60 * 60);

/// The host-wide build pool and its declared limit (see
/// `scripts/with-host-capacity.sh`; every caller must declare the same limit).
const BUILD_POOL: &str = crate::resources::HOST_BUILD_POOL;

const BUILD_POOL_LIMIT: u32 = 6;

const STATE_FILE: &str = "state.json";

const LOCK_FILE: &str = "build.lock";

/// Failure and request bookkeeping beside `CURRENT`; `state.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MainGraphState {
    pub requested_at_ms: i64,
    pub last_attempt_ms: i64,
    pub last_success_ms: i64,
    pub failures: u32,
    pub last_error: Option<String>,
    pub last_skip: Option<String>,
    pub next_attempt_ms: i64,
}

/// Where a repository's map lives and what to read it with.
pub struct Locator {
    pub repo: GitRepo,
    pub main_root: PathBuf,
    /// `<host cache>/main-graphs/<uuid>`.
    pub root: PathBuf,
}

/// What a planner decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Build,
    UpToDate,
    Throttled,
    Backoff,
    NoTrackingRef,
}

// --- the git object reader -------------------------------------------------

/// One long-lived `git cat-file --batch`.
pub(crate) struct CatFile {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Drop for CatFile {
    fn drop(&mut self) {
        // Closing stdin ends the process; reap it so no zombie outlives the lane.
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

impl BlobReader for CatFile {
    fn read_blobs(&mut self, oids: &[[u8; 20]]) -> Result<Vec<Vec<u8>>, String> {
        let mut request = String::with_capacity(oids.len() * 41);
        for oid in oids {
            request.push_str(&hex_oid(oid));
            request.push('\n');
        }
        let Self { stdin, stdout, .. } = self;
        std::thread::scope(|scope| {
            // The writer runs beside the reader: a request larger than the
            // pipe buffer would otherwise deadlock against unread output.
            let writer = scope.spawn(move || {
                stdin
                    .write_all(request.as_bytes())
                    .and_then(|()| stdin.flush())
            });
            let mut blobs = Vec::with_capacity(oids.len());
            let mut header = String::new();
            let read = (|| -> Result<(), String> {
                for oid in oids {
                    header.clear();
                    stdout
                        .read_line(&mut header)
                        .map_err(|error| format!("git cat-file read failed: {error}"))?;
                    let mut fields = header.split_whitespace();
                    let (Some(_), Some(kind), Some(size)) =
                        (fields.next(), fields.next(), fields.next())
                    else {
                        return Err(format!(
                            "git cat-file has no object {}: {}",
                            hex_oid(oid),
                            header.trim()
                        ));
                    };
                    if kind != "blob" {
                        return Err(format!("object {} is a {kind}, not a blob", hex_oid(oid)));
                    }
                    let size: usize = size
                        .parse()
                        .map_err(|_| "git cat-file returned a malformed size".to_string())?;
                    let mut body = vec![0_u8; size];
                    stdout
                        .read_exact(&mut body)
                        .map_err(|error| format!("git cat-file read failed: {error}"))?;
                    let mut newline = [0_u8; 1];
                    stdout
                        .read_exact(&mut newline)
                        .map_err(|error| format!("git cat-file read failed: {error}"))?;
                    blobs.push(body);
                }
                Ok(())
            })();
            let written = writer
                .join()
                .map_err(|_| "git cat-file writer panicked".to_string())?;
            read?;
            written.map_err(|error| format!("git cat-file write failed: {error}"))?;
            Ok(blobs)
        })
    }
}

// --- the build -----------------------------------------------------------

/// What the caller asked of [`build`].
#[derive(Debug, Clone, Copy, Default)]
pub struct BuildRequest {
    /// Build even when the map is current or throttled.
    pub force: bool,
    /// Ignore the stored map and extract every file again.
    pub full: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Built,
    UpToDate,
    Throttled,
    Backoff,
    SkippedCapacity,
    Busy,
    NoTrackingRef,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct BuildReport {
    pub outcome: Outcome,
    pub reason: Option<String>,
    pub commit: Option<String>,
    pub incremental: bool,
    pub full_reason: Option<String>,
    pub files: usize,
    pub parsed_files: usize,
    pub files_reparsed: usize,
    pub edges: usize,
    pub unresolved_local: usize,
    pub phases_ms: std::collections::BTreeMap<String, u64>,
    pub elapsed_ms: u64,
    pub generation_bytes: u64,
    pub graph_root: PathBuf,
}

/// One unit of the host build pool, held until [`release_capacity`].
struct CapacityHold {
    coordinator: crate::HostResourceCoordinator,
    grant: crate::HostResourceGrant,
}

// --- requesting a build from the tick ---------------------------------------

/// What a request did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestOutcome {
    Spawned,
    NotDue(Decision),
    AlreadyRequested,
    Unavailable,
}

// --- reading ----------------------------------------------------------------

/// The map for a repository's main, with how far it trails the tracking ref.
pub struct LoadedMainGraph {
    pub graph: MainGraph,
    pub map: ImportMap,
    pub tracking_ref: Option<String>,
    pub tracking_commit: Option<String>,
    pub commits_behind: Option<u64>,
    pub repo: GitRepo,
    pub root: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
pub struct RelatedReport {
    pub source: &'static str,
    /// `complete`, or `unavailable` with a reason.
    pub status: &'static str,
    pub reason: Option<String>,
    pub label: Option<String>,
    pub graph_commit: Option<String>,
    pub tracking_ref: Option<String>,
    pub commits_behind: Option<u64>,
    pub built_at_ms: Option<i64>,
    pub results: Vec<Related>,
    pub elapsed_ms: u64,
}

/// `main-graph status`: what is built, how far behind, and the lane's state.
#[derive(Debug, Clone, Serialize)]
pub struct StatusReport {
    pub built: bool,
    pub graph_root: PathBuf,
    pub label: Option<String>,
    pub meta: Option<MainGraphMeta>,
    pub commits_behind: Option<u64>,
    pub decision: Decision,
    pub state: MainGraphState,
}
