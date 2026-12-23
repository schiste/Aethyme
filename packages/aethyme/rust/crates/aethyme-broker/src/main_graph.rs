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

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use aethyme_graph_indexer::import_map::{
    BlobReader, BuildOptions, BuildStats, TreeEntry, build_import_map,
};
use aethyme_graph_storage::main_graph::{
    ImportMap, MAIN_GRAPH_SCHEMA_VERSION, MainGraph, MainGraphMeta, Related, main_graph_root,
    publish_generation,
};
use serde::{Deserialize, Serialize};

use crate::git::GitRepo;
use crate::phase_telemetry;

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
const BUILD_POOL: &str = "aethyme-host-build";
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

/// Resolve the repository containing `path` (any worktree) to its map root.
pub fn locate(path: &Path) -> Result<Locator, String> {
    locate_in(path, None)
}

/// [`locate`] with an explicit map root, for tests and ephemeral builds.
pub fn locate_in(path: &Path, root_override: Option<PathBuf>) -> Result<Locator, String> {
    let repo = {
        let _span = phase_telemetry::span("main_graph_locate_discover");
        GitRepo::discover(path)
            .map_err(|error| format!("{} is not in a Git repository: {error}", path.display()))?
    };
    let main_root = {
        let _span = phase_telemetry::span("main_graph_locate_main_root");
        repo.main_root()
            .map_err(|error| format!("cannot resolve the main checkout: {error}"))?
    };
    let root = match root_override {
        Some(root) => root,
        None => {
            let _span = phase_telemetry::span("main_graph_locate_identity");
            let common = repo
                .git_common_dir()
                .map_err(|error| format!("cannot resolve the Git common directory: {error}"))?;
            let common = std::fs::canonicalize(&common).unwrap_or(common);
            let uuid = crate::store::repository_identity::read_repository_uuid_marker(&common)
                .map_err(|error| format!("cannot read the repository identity: {error}"))?
                .unwrap_or_default();
            main_graph_root(&uuid).ok_or_else(|| {
                "this repository has no identity marker yet; run `aethyme broker status` once, or set AETHYME_MAIN_GRAPH_DIR".to_string()
            })?
        }
    };
    Ok(Locator {
        repo,
        main_root,
        root,
    })
}

fn load_state(root: &Path) -> MainGraphState {
    std::fs::read(root.join(STATE_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_state(root: &Path, state: &MainGraphState) {
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(root)?;
        let temporary = root.join(format!("{STATE_FILE}.tmp-{}", std::process::id()));
        std::fs::write(
            &temporary,
            serde_json::to_vec_pretty(state).map_err(std::io::Error::other)?,
        )?;
        std::fs::rename(temporary, root.join(STATE_FILE))
    };
    crate::warn_unrecorded("record the main graph state", write());
}

/// The tracking ref the map follows: `(<remote>/<branch>, commit)`.
pub(crate) fn tracking(repo: &GitRepo) -> Option<(String, String)> {
    let _span = phase_telemetry::span("main_graph_tracking");
    repo.upstream_default()
}

/// How many commits `tracked` has that the map's `commit` lacks.
pub(crate) fn commits_behind(repo: &GitRepo, commit: &str, tracked: &str) -> Option<u64> {
    if tracked == commit {
        return Some(0);
    }
    let _span = phase_telemetry::span("main_graph_related_behind");
    repo.commit_count_between(commit, tracked).ok()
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

/// Decide whether a build is due. Cheap: one `CURRENT` read, the tracking ref,
/// and (only when throttled) one `diff-tree`.
pub fn plan(locator: &Locator, now_ms: i64, force: bool) -> Decision {
    let _span = phase_telemetry::span("main_graph_plan");
    let Some((_, commit)) = tracking(&locator.repo) else {
        return Decision::NoTrackingRef;
    };
    let current = MainGraph::resolve_root(&locator.root).ok().flatten();
    if force {
        return Decision::Build;
    }
    let Some(current) = current else {
        return backoff_or(locator, now_ms, Decision::Build);
    };
    if current.meta.commit == commit {
        return Decision::UpToDate;
    }
    let state = load_state(&locator.root);
    if now_ms < state.next_attempt_ms {
        return Decision::Backoff;
    }
    let age_ms = now_ms.saturating_sub(current.meta.built_at_ms);
    if age_ms < i64::try_from(MIN_REBUILD_INTERVAL.as_millis()).unwrap_or(i64::MAX) {
        return match changed_file_count(&locator.main_root, &current.meta.commit, &commit) {
            Some(count) if count <= OVERLAY_CAP => Decision::Throttled,
            _ => Decision::Build,
        };
    }
    Decision::Build
}

fn backoff_or(locator: &Locator, now_ms: i64, otherwise: Decision) -> Decision {
    if now_ms < load_state(&locator.root).next_attempt_ms {
        Decision::Backoff
    } else {
        otherwise
    }
}

pub(crate) fn git_in(root: &Path) -> Command {
    let mut command = crate::git::git_command();
    command.current_dir(root).env("GIT_OPTIONAL_LOCKS", "0");
    command
}

/// Files that differ between two commits; `None` when either is unreadable.
fn changed_file_count(root: &Path, from: &str, to: &str) -> Option<usize> {
    let output = git_in(root)
        .args(["diff-tree", "-r", "--name-only", "-z", from, to])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output.status.success().then(|| {
        output
            .stdout
            .split(|byte| *byte == 0)
            .filter(|name| !name.is_empty())
            .count()
    })
}

// --- the git object reader -------------------------------------------------

fn hex_oid(oid: &[u8; 20]) -> String {
    use std::fmt::Write as _;
    oid.iter()
        .fold(String::with_capacity(40), |mut text, byte| {
            write!(text, "{byte:02x}").ok();
            text
        })
}

pub(crate) fn parse_oid(text: &str) -> Option<[u8; 20]> {
    if text.len() != 40 {
        return None;
    }
    let mut oid = [0_u8; 20];
    for (position, byte) in oid.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(position * 2..position * 2 + 2)?, 16).ok()?;
    }
    Some(oid)
}

/// One long-lived `git cat-file --batch`.
pub(crate) struct CatFile {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl CatFile {
    pub(crate) fn spawn(root: &Path) -> Result<Self, String> {
        let mut child = git_in(root)
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("cannot start git cat-file: {error}"))?;
        let stdin = child.stdin.take().ok_or("git cat-file has no stdin")?;
        let stdout = child.stdout.take().ok_or("git cat-file has no stdout")?;
        Ok(Self {
            child,
            stdin,
            stdout: BufReader::with_capacity(1 << 20, stdout),
        })
    }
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

/// `git ls-tree -r -z -l --full-tree <commit>`: every tracked blob.
pub(crate) fn snapshot(root: &Path, commit: &str) -> Result<Vec<TreeEntry>, String> {
    let output = git_in(root)
        .args(["ls-tree", "-r", "-z", "-l", "--full-tree", commit])
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| format!("cannot run git ls-tree: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git ls-tree {commit} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let mut entries = Vec::new();
    for record in output.stdout.split(|byte| *byte == 0) {
        if record.is_empty() {
            continue;
        }
        let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
            return Err("git ls-tree returned a malformed record".into());
        };
        let meta = String::from_utf8_lossy(&record[..tab]);
        let mut fields = meta.split_whitespace();
        let (Some(mode), Some(kind), Some(oid), Some(size)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Err("git ls-tree returned a malformed record".into());
        };
        // Submodules and symbolic links are not files of this repository.
        if kind != "blob" || mode == "120000" {
            continue;
        }
        let Some(oid) = parse_oid(oid) else {
            return Err("only SHA-1 repositories are supported".into());
        };
        let Ok(path) = std::str::from_utf8(&record[tab + 1..]) else {
            continue;
        };
        entries.push(TreeEntry {
            path: path.to_string(),
            oid,
            size: size.parse().unwrap_or(0),
        });
    }
    Ok(entries)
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

impl BuildReport {
    fn bare(outcome: Outcome, reason: Option<String>, locator: &Locator, started: Instant) -> Self {
        Self {
            outcome,
            reason,
            commit: None,
            incremental: false,
            full_reason: None,
            files: 0,
            parsed_files: 0,
            files_reparsed: 0,
            edges: 0,
            unresolved_local: 0,
            phases_ms: std::collections::BTreeMap::new(),
            elapsed_ms: millis(started.elapsed()),
            generation_bytes: 0,
            graph_root: locator.root.clone(),
        }
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn ms_i64(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

/// Build the map for the tracking ref's commit, when one is due.
///
/// Safe to run concurrently: the lane lock admits one builder per
/// repository, a second returns [`Outcome::Busy`]. The host-capacity grant is
/// one unit with a five second wait; without it the build is skipped and
/// planned again at the next request.
pub fn build(start: &Path, request: BuildRequest) -> Result<BuildReport, String> {
    let locator = locate(start)?;
    build_with(
        &locator,
        request,
        &mut |locator| acquire_capacity(locator).map(Some),
        true,
    )
}

/// [`build`] with the capacity grant and the priority drop injected.
fn build_with(
    locator: &Locator,
    request: BuildRequest,
    capacity: &mut dyn FnMut(&Locator) -> Result<Option<CapacityHold>, String>,
    background: bool,
) -> Result<BuildReport, String> {
    let started = Instant::now();
    let _total = phase_telemetry::span("main_graph_build");
    std::fs::create_dir_all(&locator.root)
        .map_err(|error| format!("cannot create {}: {error}", locator.root.display()))?;

    let lock_file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(locator.root.join(LOCK_FILE))
        .map_err(|error| format!("cannot open the build lock: {error}"))?;
    let Some(_lane) = crate::file_lock::ExclusiveFileLock::try_acquire(lock_file)
        .map_err(|error| format!("cannot take the build lock: {error}"))?
    else {
        phase_telemetry::add("main_graph_build_busy", Duration::ZERO);
        return Ok(BuildReport::bare(Outcome::Busy, None, locator, started));
    };

    // Plan under the lock: another lane may just have finished.
    let now = crate::clock::epoch_ms();
    match plan(locator, now, request.force) {
        Decision::Build => {}
        Decision::UpToDate => {
            return Ok(BuildReport::bare(Outcome::UpToDate, None, locator, started));
        }
        Decision::Throttled => {
            phase_telemetry::add("main_graph_build_throttled", Duration::ZERO);
            return Ok(BuildReport::bare(
                Outcome::Throttled,
                None,
                locator,
                started,
            ));
        }
        Decision::Backoff => {
            phase_telemetry::add("main_graph_build_backoff", Duration::ZERO);
            return Ok(BuildReport::bare(Outcome::Backoff, None, locator, started));
        }
        Decision::NoTrackingRef => {
            return Ok(BuildReport::bare(
                Outcome::NoTrackingRef,
                Some("the repository has no fetched default branch".into()),
                locator,
                started,
            ));
        }
    }
    let Some((tracking_ref, commit)) = tracking(&locator.repo) else {
        return Ok(BuildReport::bare(
            Outcome::NoTrackingRef,
            None,
            locator,
            started,
        ));
    };

    let mut state = load_state(&locator.root);
    let grant = match capacity(locator) {
        Ok(grant) => grant,
        Err(reason) => {
            phase_telemetry::add("main_graph_build_capacity_skipped", Duration::ZERO);
            // A skip is not a failure: the request stays and the next tick plans again.
            state.last_skip = Some(reason.clone());
            save_state(&locator.root, &state);
            return Ok(BuildReport::bare(
                Outcome::SkippedCapacity,
                Some(reason),
                locator,
                started,
            ));
        }
    };

    if background {
        // The macOS background band throttles every disk read, page-ins of
        // this program included: on a busy disk a two-file build did not
        // finish in 30 minutes, with one build unit held throughout. Keep
        // ordinary disk priority there and yield CPU only.
        if cfg!(target_os = "macos") {
            crate::gc::background_priority::raise_for_retirement_lane();
        } else {
            crate::gc::background_priority::lower_current_process();
        }
    }
    state.last_attempt_ms = crate::clock::epoch_ms();
    record_attempt(&locator.root, &state);
    let result = build_generation(locator, &tracking_ref, &commit, request, started);
    if let Some(grant) = grant {
        release_capacity(grant);
    }

    match result {
        Ok(report) => {
            state.failures = 0;
            state.last_error = None;
            state.last_skip = None;
            state.next_attempt_ms = 0;
            state.last_success_ms = crate::clock::epoch_ms();
            save_state(&locator.root, &state);
            Ok(report)
        }
        Err(error) => {
            phase_telemetry::add("main_graph_build_failed", Duration::ZERO);
            state.failures = state.failures.saturating_add(1);
            let shift = state.failures.saturating_sub(1).min(10);
            let backoff = BASE_BACKOFF.saturating_mul(1 << shift).min(MAX_BACKOFF);
            state.next_attempt_ms = crate::clock::epoch_ms().saturating_add(ms_i64(backoff));
            state.last_error = Some(error.clone());
            save_state(&locator.root, &state);
            let mut report = BuildReport::bare(Outcome::Failed, Some(error), locator, started);
            report.commit = Some(commit);
            Ok(report)
        }
    }
}

/// Record an attempt as a failure before extraction starts. A build that
/// aborts the process (stack overflow, kill) never reaches the bookkeeping
/// after it, and without this the next tick would start the same build again.
/// A finished build overwrites the record. Returns what was written.
fn record_attempt(root: &Path, state: &MainGraphState) -> MainGraphState {
    let mut pending = state.clone();
    pending.failures = pending.failures.saturating_add(1);
    let shift = pending.failures.saturating_sub(1).min(10);
    let backoff = BASE_BACKOFF.saturating_mul(1 << shift).min(MAX_BACKOFF);
    pending.next_attempt_ms = state.last_attempt_ms.saturating_add(ms_i64(backoff));
    pending.last_error = Some("the previous build attempt did not finish".into());
    save_state(root, &pending);
    pending
}

/// One unit of the host build pool, held until [`release_capacity`].
struct CapacityHold {
    coordinator: crate::HostResourceCoordinator,
    grant: crate::HostResourceGrant,
}

fn acquire_capacity(locator: &Locator) -> Result<CapacityHold, String> {
    let _span = phase_telemetry::span("main_graph_build_capacity_wait");
    let mut coordinator = crate::HostResourceCoordinator::open_default()
        .map_err(|error| format!("host capacity is unavailable: {error}"))?;
    let run_id = format!(
        "main-graph-{}-{}",
        std::process::id(),
        crate::clock::epoch_ms()
    );
    let fingerprint = {
        use sha2::{Digest, Sha256};
        format!(
            "{:x}",
            Sha256::digest(locator.main_root.as_os_str().as_encoded_bytes())
        )
    };
    let request = crate::HostResourceRequest {
        schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
        request_id: run_id.clone(),
        repository: "main-graph".into(),
        worktree_fingerprint: fingerprint,
        run_id,
        ttl_seconds: 300,
        holder_pid: Some(std::process::id()),
        resources: vec![crate::resources::HostResourceRequirement {
            key: "host_build".into(),
            resource: crate::resources::HostResourceKind::Capacity {
                pool: BUILD_POOL.into(),
                units: 1,
                limit: BUILD_POOL_LIMIT,
                pressure: Some(crate::resources::CapacityPressure::Memory),
            },
        }],
    };
    let grant = coordinator
        .acquire_with_wait(&request, crate::resources::BRIEF_ACQUIRE_QUEUE_WAIT, |_| {})
        .map_err(|error| format!("no host build capacity within 5s: {error}"))?;
    Ok(CapacityHold { coordinator, grant })
}

fn release_capacity(handle: CapacityHold) {
    let mut handle = handle;
    crate::warn_unrecorded(
        "release the main graph build capacity",
        handle.coordinator.release(
            &handle.grant.lease.lease_id,
            handle.grant.lease.generation,
            &handle.grant.ownership_token,
        ),
    );
}

fn build_generation(
    locator: &Locator,
    tracking_ref: &str,
    commit: &str,
    request: BuildRequest,
    started: Instant,
) -> Result<BuildReport, String> {
    let entries = {
        let _span = phase_telemetry::span("main_graph_build_snapshot");
        snapshot(&locator.main_root, commit)?
    };

    let previous = {
        let _span = phase_telemetry::span("main_graph_build_load_previous");
        MainGraph::load_current(&locator.root).ok().flatten()
    };
    let now = crate::clock::epoch_ms();
    let mut chain = 0;
    let mut last_full_ms = now;
    let mut base_commit = None;
    let mut force_full = request.full;
    let mut previous_map: Option<&ImportMap> = None;
    if let Some((graph, map)) = &previous {
        base_commit = Some(graph.meta.commit.clone());
        chain = graph.meta.incremental_chain.saturating_add(1);
        last_full_ms = graph.meta.last_full_build_ms;
        let stale = now.saturating_sub(last_full_ms) > ms_i64(FULL_REBUILD_AGE);
        if chain > MAX_INCREMENTAL_CHAIN || stale || graph.meta.engine_version != engine_version() {
            force_full = true;
        }
        previous_map = Some(map);
    }

    let mut reader = CatFile::spawn(&locator.main_root)?;
    let options = BuildOptions {
        force_full,
        ..BuildOptions::default()
    };
    let (map, stats) = build_import_map(entries, previous_map, &options, &mut reader)?;
    drop(reader);
    record_build_phases(&stats);

    let incremental = stats.incremental;
    if !incremental {
        chain = 0;
        last_full_ms = crate::clock::epoch_ms();
    }
    let mut phases_ms = std::collections::BTreeMap::new();
    phases_ms.insert("read".to_string(), millis(stats.read));
    phases_ms.insert("extract".to_string(), millis(stats.extract));
    phases_ms.insert("resolve".to_string(), millis(stats.resolve));
    let meta = MainGraphMeta {
        schema: MAIN_GRAPH_SCHEMA_VERSION,
        commit: commit.to_string(),
        tracking_ref: tracking_ref.to_string(),
        built_at_ms: crate::clock::epoch_ms(),
        engine_version: engine_version(),
        files: stats.files,
        parsed_files: stats.parsed_files,
        edges: stats.edges,
        unresolved_local: stats.unresolved_local,
        incremental,
        base_commit: incremental.then_some(base_commit).flatten(),
        files_reparsed: stats.files_reparsed,
        incremental_chain: chain,
        last_full_build_ms: last_full_ms,
        phases_ms: phases_ms.clone(),
        coverage: stats.coverage.clone(),
    };
    let published = {
        // Encoding happens inside the publish; this span covers encode, write,
        // fsync, rename and prune.
        let _span = phase_telemetry::span("main_graph_build_swap");
        publish_generation(&locator.root, &meta, &map)
            .map_err(|error| format!("cannot publish the generation: {error}"))?
    };
    let encoded_bytes = published.map_bytes;
    phase_telemetry::add(
        if incremental {
            "main_graph_build_incremental"
        } else {
            "main_graph_build_full"
        },
        Duration::ZERO,
    );
    phase_telemetry::attach(
        "main_graph_build",
        serde_json::json!({
            "files": stats.files,
            "parsed_files": stats.parsed_files,
            "files_reparsed": stats.files_reparsed,
            "files_reused": stats.files_reused,
            "edges": stats.edges,
            "unresolved_local": stats.unresolved_local,
            "data_edges": stats.data_edges,
            "incremental": incremental,
            "full_reason": stats.full_reason,
            "generation_bytes": encoded_bytes,
        }),
    );
    Ok(BuildReport {
        outcome: Outcome::Built,
        reason: None,
        commit: Some(commit.to_string()),
        incremental,
        full_reason: stats.full_reason.map(str::to_string),
        files: stats.files,
        parsed_files: stats.parsed_files,
        files_reparsed: stats.files_reparsed,
        edges: stats.edges,
        unresolved_local: stats.unresolved_local,
        phases_ms,
        elapsed_ms: millis(started.elapsed()),
        generation_bytes: encoded_bytes,
        graph_root: locator.root.clone(),
    })
}

/// The indexer reports its phase times; they are replayed as spans here
/// because the extraction runs on worker threads, which carry no recorder.
fn record_build_phases(stats: &BuildStats) {
    phase_telemetry::add("main_graph_build_read", stats.read);
    phase_telemetry::add("main_graph_build_extract", stats.extract);
    phase_telemetry::add("main_graph_build_resolve", stats.resolve);
    phase_telemetry::add("import_map_rust", stats.rust);
    phase_telemetry::add("import_map_php", stats.php);
}

fn engine_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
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

fn lane_binary() -> Option<PathBuf> {
    let executable = std::fs::canonicalize(std::env::current_exe().ok()?).ok()?;
    let built_for_tests = executable.components().any(|component| {
        matches!(component, std::path::Component::Normal(name) if name == "target" || name == "deps")
    });
    (!built_for_tests && executable.file_name()? == "aethyme").then_some(executable)
}

/// Start a detached builder lane when the map is behind the tracking ref.
/// Cheap and never blocks on the build: the caller (the PR-watch tick) keeps
/// its own budget.
pub fn request_build(main_root: &Path) -> RequestOutcome {
    let _span = phase_telemetry::span("main_graph_request");
    if crate::host_state::path_is_ephemeral(main_root) {
        return RequestOutcome::Unavailable;
    }
    let Ok(locator) = locate(main_root) else {
        return RequestOutcome::Unavailable;
    };
    let now = crate::clock::epoch_ms();
    let decision = plan(&locator, now, false);
    if decision != Decision::Build {
        return RequestOutcome::NotDue(decision);
    }
    let mut state = load_state(&locator.root);
    if now.saturating_sub(state.requested_at_ms) < ms_i64(REQUEST_SPACING) {
        return RequestOutcome::AlreadyRequested;
    }
    let Some(binary) = lane_binary() else {
        phase_telemetry::add("main_graph_request_runtime_unverified", Duration::ZERO);
        return RequestOutcome::Unavailable;
    };
    let mut command = Command::new(binary);
    command
        .args(["broker", "advanced", "main-graph", "build"])
        .current_dir(&locator.main_root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    state.requested_at_ms = now;
    save_state(&locator.root, &state);
    match crate::bounded_output::spawn_serialized(&mut command) {
        Ok(_child) => {
            phase_telemetry::add("main_graph_request_spawned", Duration::ZERO);
            RequestOutcome::Spawned
        }
        Err(_) => {
            phase_telemetry::add("main_graph_request_spawn_failed", Duration::ZERO);
            RequestOutcome::Unavailable
        }
    }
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

/// Resolve and read the current map from any worktree. `Ok(None)` when no
/// generation has been built yet.
pub fn load_main_graph(start: &Path) -> Result<Option<LoadedMainGraph>, String> {
    let locator = {
        let _span = phase_telemetry::span("main_graph_related_resolve");
        locate(start)?
    };
    load_for(locator)
}

/// [`load_main_graph`] for an already located repository.
pub fn load_for(locator: Locator) -> Result<Option<LoadedMainGraph>, String> {
    let loaded = {
        let _span = phase_telemetry::span("main_graph_related_load");
        MainGraph::load_current(&locator.root)
            .map_err(|error| format!("cannot read the main import map: {error}"))?
    };
    let Some((graph, map)) = loaded else {
        return Ok(None);
    };
    MainGraph::touch_last_used(&locator.root);
    let (tracking_ref, tracking_commit) = match tracking(&locator.repo) {
        Some((name, commit)) => (Some(name), Some(commit)),
        None => (None, None),
    };
    let commits_behind = tracking_commit
        .as_deref()
        .and_then(|tracked| commits_behind(&locator.repo, &graph.meta.commit, tracked));
    Ok(Some(LoadedMainGraph {
        graph,
        map,
        tracking_ref,
        tracking_commit,
        commits_behind,
        repo: locator.repo,
        root: locator.root,
    }))
}

/// `as of main@<sha12>, N commits behind origin/main`.
pub fn label(loaded: &LoadedMainGraph) -> String {
    let branch = loaded
        .graph
        .meta
        .tracking_ref
        .rsplit('/')
        .next()
        .unwrap_or("main");
    let short = &loaded.graph.meta.commit[..12.min(loaded.graph.meta.commit.len())];
    match (loaded.commits_behind, loaded.tracking_ref.as_deref()) {
        (Some(1), Some(tracking)) => format!("as of {branch}@{short}, 1 commit behind {tracking}"),
        (Some(behind), Some(tracking)) => {
            format!("as of {branch}@{short}, {behind} commits behind {tracking}")
        }
        _ => format!("as of {branch}@{short}, distance to the fetched default branch unknown"),
    }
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

/// Importers, tests and docs of `paths` as of main. Paths are relative to the
/// repository root, or absolute inside the worktree `start` belongs to.
pub fn related_report(start: &Path, paths: &[String]) -> Result<RelatedReport, String> {
    let started = Instant::now();
    let unavailable = |reason: String, started: Instant| RelatedReport {
        source: "main_import_map",
        status: "unavailable",
        reason: Some(reason),
        label: None,
        graph_commit: None,
        tracking_ref: None,
        commits_behind: None,
        built_at_ms: None,
        results: Vec::new(),
        elapsed_ms: millis(started.elapsed()),
    };
    let Some(loaded) = load_main_graph(start)? else {
        return Ok(unavailable(
            "no main import map has been built yet; the PR-watch tick builds it, or run `aethyme broker advanced main-graph build`".into(),
            started,
        ));
    };
    let worktree = Some(loaded.repo.root().to_path_buf());
    let _span = phase_telemetry::span("main_graph_related_query");
    let query = loaded.map.query();
    let results = paths
        .iter()
        .map(|path| query.related(&repo_relative(path, start, worktree.as_deref())))
        .collect();
    Ok(RelatedReport {
        source: "main_import_map",
        status: "complete",
        reason: None,
        label: Some(label(&loaded)),
        graph_commit: Some(loaded.graph.meta.commit.clone()),
        tracking_ref: loaded.tracking_ref.clone(),
        commits_behind: loaded.commits_behind,
        built_at_ms: Some(loaded.graph.meta.built_at_ms),
        results,
        elapsed_ms: millis(started.elapsed()),
    })
}

/// Whether `character` can reorder or hide text on a terminal: C0/C1 control
/// characters and the invisible or bidirectional formatting characters.
fn hides_or_reorders(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{061C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{206F}'
                | '\u{FEFF}'
        )
}

/// A committed path or specifier as it is printed: control characters
/// (escape sequences, newlines, carriage returns) and bidirectional or
/// invisible formatting characters are shown escaped, so a file name cannot
/// inject terminal control codes or make one path read as another.
pub fn printable_path(path: &str) -> String {
    path.chars()
        .flat_map(|character| {
            if hides_or_reorders(character) {
                character.escape_default().collect::<Vec<_>>()
            } else {
                vec![character]
            }
        })
        .collect()
}

/// A path as the map names it: relative to the repository root, `/`-separated.
fn repo_relative(path: &str, start: &Path, toplevel: Option<&Path>) -> String {
    let candidate = Path::new(path);
    let absolute = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        start.join(candidate)
    };
    if let Some(top) = toplevel {
        let top = std::fs::canonicalize(top).unwrap_or_else(|_| top.to_path_buf());
        let resolved = std::fs::canonicalize(&absolute).unwrap_or(absolute.clone());
        if let Ok(relative) = resolved.strip_prefix(&top) {
            return relative.to_string_lossy().replace('\\', "/");
        }
    }
    path.trim_start_matches("./").to_string()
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

pub fn status(start: &Path) -> Result<StatusReport, String> {
    let locator = locate(start)?;
    let decision = plan(&locator, crate::clock::epoch_ms(), false);
    let state = load_state(&locator.root);
    let loaded = load_main_graph(start)?;
    Ok(match loaded {
        Some(loaded) => StatusReport {
            built: true,
            graph_root: locator.root,
            label: Some(label(&loaded)),
            commits_behind: loaded.commits_behind,
            meta: Some(loaded.graph.meta),
            decision,
            state,
        },
        None => StatusReport {
            built: false,
            graph_root: locator.root,
            label: None,
            meta: None,
            commits_behind: None,
            decision,
            state,
        },
    })
}

#[cfg(test)]
mod tests;
