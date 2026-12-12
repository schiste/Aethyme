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

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use aethyme_graph_indexer::import_map::{
    BlobReader, BuildOptions, TreeChange, affects_resolution, is_resolution_config,
    overlay_import_map,
};
use aethyme_graph_storage::main_graph::{
    EdgeKind, FileClass, ImportMap, Lang, MAX_RELATED_PER_LIST, ScopeWide, reached_rank,
    reason_rank,
};
use serde_json::json;

use crate::main_graph::{self, CatFile, LoadedMainGraph, git_in};
use crate::phase_telemetry;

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
/// A config blob above this is not read (matches the builder).
const MAX_CONFIG_BYTES: u64 = 512 << 10;
/// Bytes of config blobs read in one overlay.
const MAX_CONFIG_TOTAL_BYTES: u64 = 32 << 20;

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

impl FileResult {
    fn weight(&self) -> (usize, usize, usize) {
        (
            self.still_imported_by.len() + self.still_read_by.len(),
            self.tests.len(),
            self.importers.len(),
        )
    }

    fn has_content(&self) -> bool {
        !(self.importers.is_empty()
            && self.tests.is_empty()
            && self.docs.is_empty()
            && self.scope_wide.is_none()
            && self.still_imported_by.is_empty()
            && self.still_read_by.is_empty())
    }
}

struct Computed {
    block: Option<RelatedBlock>,
    /// The `push_related` attachment; recorded by the caller, once, so a
    /// worker that outlives its deadline cannot overwrite the timeout.
    attachment: serde_json::Value,
}

/// The block for a push of `head`, or `None` (with the reason recorded in the
/// command's telemetry). `main_root` is the repository's main checkout; the
/// pushed commits are in its object database.
pub fn for_push(main_root: &Path, head: &str) -> Option<RelatedBlock> {
    for_push_with(main_root, head, None, DEADLINE)
}

/// [`for_push`] with an explicit map root and deadline, for tests.
pub fn for_push_with(
    main_root: &Path,
    head: &str,
    root_override: Option<PathBuf>,
    deadline: Duration,
) -> Option<RelatedBlock> {
    try_for_push(main_root, head, root_override, deadline)
        .ok()
        .flatten()
}

/// [`for_push_with`] that says why there is no block. The reason is also
/// recorded in the command's telemetry.
pub fn try_for_push(
    main_root: &Path,
    head: &str,
    root_override: Option<PathBuf>,
    deadline: Duration,
) -> Result<Option<RelatedBlock>, String> {
    let _span = phase_telemetry::span("push_related");
    let started = Instant::now();
    let timings = Arc::new(Mutex::new(Timings::default()));
    let (sender, receiver) = mpsc::channel();
    // Recording is per thread: hand the command's recorder to the worker so
    // its step spans and its git children are counted where they happen.
    let recorder = phase_telemetry::active();
    let worker = {
        let (main_root, head, timings) =
            (main_root.to_path_buf(), head.to_string(), timings.clone());
        std::thread::Builder::new()
            .name("push-related".into())
            .spawn(move || {
                let _installed = recorder.map(phase_telemetry::install);
                let outcome = compute(
                    &main_root,
                    &head,
                    root_override,
                    started + deadline,
                    &timings,
                );
                // The receiver is gone after a timeout; nothing to tell.
                sender.send(outcome).ok();
            })
    };
    let outcome = match worker {
        Err(error) => Err(format!("cannot start the related worker: {error}")),
        Ok(_) => match receiver.recv_timeout(deadline) {
            Ok(outcome) => outcome,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                phase_telemetry::add("push_related_timeout", Duration::ZERO);
                Err(format!("not ready within {} ms", deadline.as_millis()))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err("the related worker stopped without an answer".into())
            }
        },
    };
    match outcome {
        Ok(Computed {
            mut block,
            attachment,
        }) => {
            phase_telemetry::attach("push_related", attachment);
            if let (Some(block), Ok(timings)) = (block.as_mut(), timings.lock()) {
                block.steps = timings
                    .steps
                    .iter()
                    .map(|(name, took)| (*name, took.as_secs_f64() * 1000.0))
                    .collect();
            }
            Ok(block)
        }
        Err(reason) => {
            phase_telemetry::add("push_related_unavailable", Duration::ZERO);
            phase_telemetry::attach(
                "push_related",
                json!({
                    "status": "unavailable",
                    "reason": reason,
                    "elapsed_ms": started.elapsed().as_millis() as u64,
                }),
            );
            Err(reason)
        }
    }
}

fn step<T>(
    timings: &Mutex<Timings>,
    name: &'static str,
    deadline: Instant,
    work: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    if Instant::now() >= deadline {
        return Err(format!("deadline passed before {name}"));
    }
    let started = Instant::now();
    let result = work();
    let elapsed = started.elapsed();
    phase_telemetry::add(name, elapsed);
    if let Ok(mut timings) = timings.lock() {
        timings.steps.push((name, elapsed));
    }
    result
}

fn compute(
    main_root: &Path,
    head: &str,
    root_override: Option<PathBuf>,
    deadline: Instant,
    timings: &Mutex<Timings>,
) -> Result<Computed, String> {
    let started = Instant::now();
    let locator = step(timings, "push_related_resolve", deadline, || {
        main_graph::locate_in(main_root, root_override)
    })?;
    let mut loaded = step(timings, "push_related_load", deadline, || {
        main_graph::load_for(locator)
    })?
    .ok_or_else(|| "no main import map has been built yet".to_string())?;
    let graph_commit = loaded.graph.meta.commit.clone();

    // Two reads of Git that do not depend on each other: the agent's own
    // change (against the fetched default branch, else the map) and what
    // differs between the map's commit and the pushed HEAD.
    let base_ref = loaded
        .tracking_commit
        .clone()
        .unwrap_or_else(|| graph_commit.clone());
    let (changed, raw) = step(timings, "push_related_overlay_diff", deadline, || {
        std::thread::scope(|scope| {
            let recorder = phase_telemetry::active();
            let own = scope.spawn(|| {
                let _installed = recorder.map(phase_telemetry::install);
                let base = {
                    let _span = phase_telemetry::span("push_related_merge_base");
                    merge_base(main_root, &base_ref, head)
                        .unwrap_or_else(|| graph_commit.clone())
                };
                let _span = phase_telemetry::span("push_related_diff_own");
                diff_name_status(main_root, &base, head)
            });
            let raw = if graph_commit == head {
                Ok(Vec::new())
            } else {
                let _span = phase_telemetry::span("push_related_diff_overlay");
                diff_raw(main_root, &graph_commit, head)
            };
            let own = own
                .join()
                .map_err(|_| "the diff worker panicked".to_string())??;
            Ok((own, raw?))
        })
    })?;
    let overlay_paths: Vec<&str> = raw.iter().map(|entry| entry.path()).collect();

    let mut partial: Option<String> = None;
    if overlay_paths.len() > OVERLAY_CAP {
        partial = Some(format!(
            "the map is {} files behind your HEAD (limit {OVERLAY_CAP})",
            overlay_paths.len()
        ));
    } else if overlay_paths.iter().any(|path| affects_resolution(path)) {
        partial =
            Some("a tsconfig, package.json or Python root marker differs from the map".to_string());
    }

    // Importers of files the change deletes are read from the map they were
    // in, before the overlay replaces it.
    let old_importers = deleted_importers(&loaded.map, &changed);
    let overlay_count = overlay_paths.len();
    let mut overlaid = 0;
    if partial.is_none() && !raw.is_empty() {
        let map = std::mem::replace(&mut loaded.map, ImportMap::empty());
        let patched = step(timings, "push_related_overlay_parse", deadline, || {
            overlay_to_head(main_root, head, map, &raw)
        })?;
        loaded.map = patched.0;
        overlaid = patched.1;
    }
    let current: &ImportMap = &loaded.map;

    let queried = step(timings, "push_related_query", deadline, || {
        Ok(query(current, &changed, &old_importers, partial.is_none()))
    })?;

    let block = step(timings, "push_related_render", deadline, || {
        Ok(render(
            &loaded,
            &queried,
            changed.len(),
            !queried.examined_all,
            overlaid,
            partial.as_deref(),
            started.elapsed(),
        ))
    })?;

    let attachment = json!({
        "status": if partial.is_some() { "partial" } else { "complete" },
        "changed_files": changed.len(),
        "overlay_files": overlay_count,
        "tests": queried.tests_union.len(),
        "tests_total": queried.tests_union_total,
        "scope_wide_files": queried.scope_wide.len(),
        "commits_behind": loaded.commits_behind,
        "reason": partial,
        "elapsed_ms": started.elapsed().as_millis() as u64,
    });
    Ok(Computed { block, attachment })
}

/// `map` (the default branch's import map) patched to the tree of `head`:
/// every file in `raw` is re-read from Git objects. Returns the patched map
/// and how many files were re-parsed. The caller has already refused an
/// overlay past [`OVERLAY_CAP`] or one a resolution config changes.
pub(crate) fn overlay_to_head(
    main_root: &Path,
    head: &str,
    map: ImportMap,
    raw: &[RawChange],
) -> Result<(ImportMap, usize), String> {
    let config_paths: Vec<&str> = map
        .files
        .iter()
        .map(|file| file.path.as_str())
        .filter(|path| is_resolution_config(path))
        .take(2000)
        .collect();
    let configs_span = phase_telemetry::span("push_related_overlay_configs");
    let mut reader = CatFile::spawn(main_root)?;
    let mut configs: HashMap<String, Vec<u8>> = HashMap::new();
    let found = tree_oids(main_root, head, &config_paths)?;
    // Sizes first: nothing over its limit is read or allocated.
    let config_sizes = blob_sizes(
        main_root,
        &found.iter().map(|(_, oid)| *oid).collect::<Vec<_>>(),
    )?;
    let mut budget = MAX_CONFIG_TOTAL_BYTES;
    let mut wanted: Vec<&(String, [u8; 20])> = Vec::new();
    for (entry, size) in found.iter().zip(&config_sizes) {
        if *size <= MAX_CONFIG_BYTES && *size <= budget {
            budget -= *size;
            wanted.push(entry);
        }
    }
    for chunk in wanted.chunks(128) {
        let oids: Vec<[u8; 20]> = chunk.iter().map(|(_, oid)| *oid).collect();
        for ((path, _), blob) in chunk.iter().zip(reader.read_blobs(&oids)?) {
            configs.insert(path.clone(), blob);
        }
    }
    drop(configs_span);
    let sizes_span = phase_telemetry::span("push_related_overlay_sizes");
    let upsert_oids: Vec<[u8; 20]> = raw
        .iter()
        .filter(|entry| entry.status != 'D')
        .map(|entry| entry.oid)
        .collect();
    let sizes: HashMap<[u8; 20], u64> = upsert_oids
        .iter()
        .copied()
        .zip(blob_sizes(main_root, &upsert_oids)?)
        .collect();
    let changes = raw
        .iter()
        .filter_map(|entry| entry.tree_change(&sizes))
        .collect();
    drop(sizes_span);
    let _patch_span = phase_telemetry::span("push_related_overlay_patch");
    let (patched, stats) = overlay_import_map(
        map,
        changes,
        &configs,
        &BuildOptions::default(),
        &mut reader,
    )?;
    phase_telemetry::add("push_related_overlay_blob_read", stats.read);
    phase_telemetry::add("push_related_overlay_extract", stats.extract);
    phase_telemetry::add("push_related_overlay_re_resolve", stats.resolve);
    Ok((patched, stats.files_reparsed))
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

impl RawChange {
    pub(crate) fn path(&self) -> &str {
        &self.path
    }

    /// What the map must do about it; symbolic links and submodules are not files.
    fn tree_change(&self, sizes: &HashMap<[u8; 20], u64>) -> Option<TreeChange> {
        let linked = matches!(self.mode.as_str(), "120000" | "160000");
        if self.status == 'D' || linked {
            return Some(TreeChange::Delete {
                path: self.path.clone(),
            });
        }
        Some(TreeChange::Upsert {
            path: self.path.clone(),
            oid: self.oid,
            size: sizes.get(&self.oid).copied().unwrap_or(u64::MAX),
        })
    }
}

use crate::main_graph::parse_oid;

/// `git diff-tree -r --raw -z --no-renames from to`.
pub(crate) fn diff_raw(root: &Path, from: &str, to: &str) -> Result<Vec<RawChange>, String> {
    let output = git_in(root)
        .args(["diff-tree", "-r", "--raw", "-z", "--no-renames", from, to])
        .stderr(Stdio::null())
        .output()
        .map_err(|error| format!("cannot run git diff-tree: {error}"))?;
    if !output.status.success() {
        return Err(format!("git diff-tree {from} {to} failed"));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut tokens = text.split('\0').filter(|token| !token.is_empty());
    let mut changes = Vec::new();
    while let Some(meta) = tokens.next() {
        let Some(path) = tokens.next() else {
            return Err("git diff-tree returned a malformed entry".into());
        };
        // `:<old mode> <new mode> <old oid> <new oid> <status>`
        let fields: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        let [_, mode, _, oid, status] = fields[..] else {
            return Err("git diff-tree returned a malformed record".into());
        };
        let Some(oid) = parse_oid(oid) else {
            return Err("only SHA-1 repositories are supported".into());
        };
        changes.push(RawChange {
            path: path.to_string(),
            status: status.chars().next().unwrap_or('M'),
            mode: mode.to_string(),
            oid,
        });
    }
    Ok(changes)
}

/// Object sizes by `git cat-file --batch-check`; `u64::MAX` for a missing object.
pub(crate) fn blob_sizes(root: &Path, oids: &[[u8; 20]]) -> Result<Vec<u64>, String> {
    use std::io::Write as _;
    if oids.is_empty() {
        return Ok(Vec::new());
    }
    let mut child = git_in(root)
        .args(["cat-file", "--batch-check=%(objectsize)"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("cannot start git cat-file: {error}"))?;
    let mut stdin = child.stdin.take().ok_or("git cat-file has no stdin")?;
    let request: String = oids
        .iter()
        .map(|oid| {
            let mut line = oid
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            line.push('\n');
            line
        })
        .collect();
    let writer = std::thread::spawn(move || stdin.write_all(request.as_bytes()));
    let output = child
        .wait_with_output()
        .map_err(|error| format!("git cat-file failed: {error}"))?;
    writer.join().ok();
    let sizes: Vec<u64> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim().parse().unwrap_or(u64::MAX))
        .collect();
    if sizes.len() != oids.len() {
        return Err("git cat-file --batch-check returned the wrong number of sizes".into());
    }
    Ok(sizes)
}

pub(crate) fn merge_base(root: &Path, a: &str, b: &str) -> Option<String> {
    let output = git_in(root)
        .args(["merge-base", a, b])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Blob ids of `paths` in `commit`'s tree (`git ls-tree -z`, no recursion
/// needed for explicit file paths).
pub(crate) fn tree_oids(
    root: &Path,
    commit: &str,
    paths: &[&str],
) -> Result<Vec<(String, [u8; 20])>, String> {
    let mut found = Vec::with_capacity(paths.len());
    for chunk in paths.chunks(400) {
        let output = git_in(root)
            .args(["ls-tree", "-z", commit, "--"])
            .args(chunk)
            .stderr(Stdio::null())
            .output()
            .map_err(|error| format!("cannot run git ls-tree: {error}"))?;
        if !output.status.success() {
            return Err(format!("git ls-tree {commit} failed"));
        }
        for record in output.stdout.split(|byte| *byte == 0) {
            let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
                continue;
            };
            let meta = String::from_utf8_lossy(&record[..tab]);
            let fields: Vec<&str> = meta.split_whitespace().collect();
            let [_, "blob", oid] = fields[..] else {
                continue;
            };
            let (Some(oid), Ok(path)) = (parse_oid(oid), std::str::from_utf8(&record[tab + 1..]))
            else {
                continue;
            };
            found.push((path.to_string(), oid));
        }
    }
    Ok(found)
}

/// `git diff-tree -r -M --name-status -z from to`, one entry per changed path.
pub(crate) fn diff_name_status(
    root: &Path,
    from: &str,
    to: &str,
) -> Result<Vec<(String, Change)>, String> {
    let output = git_in(root)
        .args(["diff-tree", "-r", "-M", "--name-status", "-z", from, to])
        .stderr(Stdio::null())
        .output()
        .map_err(|error| format!("cannot run git diff-tree: {error}"))?;
    if !output.status.success() {
        return Err(format!("git diff-tree {from} {to} failed"));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut tokens = text.split('\0').filter(|token| !token.is_empty());
    let mut changes = Vec::new();
    while let Some(status) = tokens.next() {
        match status.chars().next() {
            Some('R') => {
                let (Some(old), Some(new)) = (tokens.next(), tokens.next()) else {
                    return Err("git diff-tree returned a malformed rename".into());
                };
                changes.push((
                    new.to_string(),
                    Change::Renamed {
                        from: old.to_string(),
                    },
                ));
            }
            Some('C') => {
                // A copy leaves the source in place; the copy is an addition.
                let (Some(_), Some(new)) = (tokens.next(), tokens.next()) else {
                    return Err("git diff-tree returned a malformed copy".into());
                };
                changes.push((new.to_string(), Change::Added));
            }
            Some(code) => {
                let Some(path) = tokens.next() else {
                    return Err("git diff-tree returned a malformed entry".into());
                };
                let change = match code {
                    'A' => Change::Added,
                    'D' => Change::Deleted,
                    _ => Change::Modified,
                };
                changes.push((path.to_string(), change));
            }
            None => {}
        }
    }
    Ok(changes)
}

// --- the query ---------------------------------------------------------

/// Name of the tier of a combined test rank.
fn tier_name(rank: u8) -> &'static str {
    match rank / 8 {
        0 => "import",
        1 => "data",
        _ => "data_2hop",
    }
}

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

/// Related files of every changed file. Returns the per-file results (those
/// with something to say, heaviest first), unsupported changed paths, whether
/// every changed file was examined, and the union of related tests.
fn query(
    current: &ImportMap,
    changed: &[(String, Change)],
    old_importers: &HashMap<String, Vec<(String, bool)>>,
    exact: bool,
) -> Queried {
    let in_diff: HashSet<&str> = changed
        .iter()
        .flat_map(|(path, change)| {
            let old = match change {
                Change::Renamed { from } => Some(from.as_str()),
                _ => None,
            };
            std::iter::once(path.as_str()).chain(old)
        })
        .collect();
    let current_query = current.query();

    let mut results = Vec::new();
    let mut unsupported = Vec::new();
    // Best (tier rank, place within that tier of the file's own list) per test.
    let mut tests_union: BTreeMap<String, (u8, usize)> = BTreeMap::new();
    let mut scope_wide: Vec<ScopeWide> = Vec::new();
    let examined_all = changed.len() <= MAX_EXAMINED;
    for (path, change) in changed.iter().take(MAX_EXAMINED) {
        let mut result = FileResult {
            path: path.clone(),
            ..FileResult::default()
        };
        match change {
            Change::Deleted => {
                result.change = Some("deleted");
                result.still_imported_by =
                    still_importers(old_importers, current, path, &in_diff, exact, false);
                result.still_read_by =
                    still_importers(old_importers, current, path, &in_diff, exact, true);
            }
            other => {
                result.change = Some(match other {
                    Change::Added => "added",
                    Change::Renamed { .. } => "renamed",
                    _ => "modified",
                });
                if let Change::Renamed { from } = other {
                    result.from = Some(from.clone());
                    result.still_imported_by =
                        still_importers(old_importers, current, from, &in_diff, exact, false);
                    result.still_read_by =
                        still_importers(old_importers, current, from, &in_diff, exact, true);
                }
                let related = current_query.related(path);
                if !related.known {
                    unsupported.push(path.clone());
                    continue;
                }
                let has_edges = !(related.importers.is_empty() && related.tests.is_empty());
                let supported = has_edges
                    || related.scope_wide.is_some()
                    || current
                        .file_index(path)
                        .map(|index| &current.files[index])
                        .is_some_and(|file| {
                            file.lang != Lang::Unparsed
                                || matches!(
                                    file.class,
                                    FileClass::Doc | FileClass::Test | FileClass::Config
                                )
                        });
                if !supported {
                    unsupported.push(path.clone());
                    continue;
                }
                result.through_barrel = related
                    .importers
                    .iter()
                    .chain(&related.tests)
                    .filter(|hit| hit.reason == "barrel")
                    .count();
                result.importers_total = related.importers_total;
                result.tests_total = related.tests_total;
                result.importers = related.importers.into_iter().map(|hit| hit.path).collect();
                for hit in related.tests {
                    if in_diff.contains(hit.path.as_str()) {
                        result.tests_in_diff.push(hit.path.clone());
                    }
                    result
                        .test_ranks
                        .push(reached_rank(&hit.reached) * 8 + reason_rank(&hit.reason));
                    result.tests.push(hit.path);
                }
                result.docs = related.docs.into_iter().map(|hit| hit.path).collect();
                if let Some(scope) = related.scope_wide {
                    scope_wide.push(scope.clone());
                    result.scope_wide = Some(scope);
                }
            }
        }
        // Each file's list is already nearest first, so a test's place in its
        // tier says how strongly that file points at it. Ordering the union by
        // place interleaves the files instead of listing them by path.
        let mut placed: HashMap<u8, usize> = HashMap::new();
        for (test, rank) in result.tests.iter().zip(&result.test_ranks) {
            let place = placed.entry(*rank).or_insert(0);
            let best = tests_union.entry(test.clone()).or_insert((*rank, *place));
            *best = (*best).min((*rank, *place));
            *place += 1;
        }
        if result.has_content() {
            results.push(result);
        }
    }
    results.sort_by(|a, b| b.weight().cmp(&a.weight()).then(a.path.cmp(&b.path)));
    let tests_union_total = tests_union.len();
    let mut tests_union_tiers = [0_usize; 3];
    for (rank, _) in tests_union.values() {
        tests_union_tiers[usize::from(*rank / 8).min(2)] += 1;
    }
    let mut ranked: Vec<(u8, usize, String)> = tests_union
        .into_iter()
        .map(|(path, (rank, place))| (rank, place, path))
        .collect();
    ranked.sort();
    ranked.truncate(MAX_RELATED_PER_LIST);
    Queried {
        results,
        unsupported,
        examined_all,
        tests_union_reached: ranked.iter().map(|(rank, _, _)| tier_name(*rank)).collect(),
        tests_union: ranked.into_iter().map(|(_, _, path)| path).collect(),
        tests_union_tiers,
        tests_union_total,
        scope_wide,
    }
}

/// Importers (or, with `data`, readers that name it in a string literal), in
/// the map a path was deleted from, that still exist at the pushed HEAD, are
/// not part of the change and (when the map was corrected for the HEAD) still
/// hold a reference of that kind that resolves to nothing.
fn still_importers(
    old_importers: &HashMap<String, Vec<(String, bool)>>,
    current: &ImportMap,
    path: &str,
    in_diff: &HashSet<&str>,
    exact: bool,
    data: bool,
) -> Vec<String> {
    old_importers
        .get(path)
        .into_iter()
        .flatten()
        .filter(|(_, is_data)| *is_data == data)
        .map(|(importer, _)| importer)
        .filter(|importer| !in_diff.contains(importer.as_str()))
        .filter(|importer| {
            current
                .file_index(importer)
                .map(|index| &current.files[index])
                .is_some_and(|file| {
                    !exact
                        || file.refs.iter().any(|reference| {
                            reference.targets.is_empty()
                                && if data {
                                    reference.kind == EdgeKind::DataRef
                                } else {
                                    reference.kind != EdgeKind::DataRef
                                        && (reference.spec.starts_with('.')
                                            || reference.spec.starts_with("@/")
                                            || reference.spec.starts_with("~/"))
                                }
                        })
                })
        })
        .cloned()
        .collect()
}

/// Importers of every path the change deletes or renames away, from `map`,
/// each with whether it reads the path as data rather than importing it.
fn deleted_importers(
    map: &ImportMap,
    changed: &[(String, Change)],
) -> HashMap<String, Vec<(String, bool)>> {
    let gone: Vec<&str> = changed
        .iter()
        .filter_map(|(path, change)| match change {
            Change::Deleted => Some(path.as_str()),
            Change::Renamed { from } => Some(from.as_str()),
            _ => None,
        })
        .collect();
    if gone.is_empty() {
        return HashMap::new();
    }
    let query = map.query();
    gone.into_iter()
        .map(|path| {
            let importers = query
                .related(path)
                .importers
                .into_iter()
                .map(|hit| {
                    let data = hit.reason == "data";
                    (hit.path, data)
                })
                .collect();
            (path.to_string(), importers)
        })
        .collect()
}

// --- rendering ---------------------------------------------------------

/// A path as it is printed (see [`main_graph::printable_path`]), then the
/// front is trimmed to fit.
fn short(path: &str) -> String {
    const KEEP: usize = 48;
    let safe = main_graph::printable_path(path);
    if safe.chars().count() <= KEEP {
        return safe;
    }
    let tail: String = safe
        .chars()
        .rev()
        .take(KEEP - 1)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("\u{2026}{tail}")
}

fn list(paths: &[String], shown: usize) -> String {
    let head: Vec<String> = paths.iter().take(shown).map(|path| short(path)).collect();
    let more = paths.len().saturating_sub(shown);
    if more > 0 {
        format!("{} (+{more})", head.join(", "))
    } else {
        head.join(", ")
    }
}

fn plural(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

#[allow(clippy::too_many_arguments)]
fn render(
    loaded: &LoadedMainGraph,
    queried: &Queried,
    changed_total: usize,
    truncated: bool,
    overlaid: usize,
    partial: Option<&str>,
    elapsed: Duration,
) -> Option<RelatedBlock> {
    let Queried {
        results,
        unsupported,
        tests_union,
        tests_union_reached,
        tests_union_tiers,
        tests_union_total,
        scope_wide,
        ..
    } = queried;
    let data_tests = tests_union_tiers[1] + tests_union_tiers[2];
    let label = main_graph::label(loaded);
    let warnings: Vec<&FileResult> = results
        .iter()
        .filter(|result| !result.still_imported_by.is_empty() || !result.still_read_by.is_empty())
        .collect();
    let have_content = !results.is_empty();
    // Nothing to say about a change the map does not cover (docs aside).
    if !have_content && unsupported.len() >= changed_total && partial.is_none() {
        return None;
    }

    let mut lines = Vec::new();
    let basis = match partial {
        Some(reason) => format!("{label}; answered from main only, {reason}"),
        None if overlaid > 0 => format!(
            "{label}; {} re-read for your HEAD",
            plural(overlaid, "file")
        ),
        None => label.clone(),
    };
    if !have_content {
        lines.push(format!(
            "  Related ({basis}): none found for {}",
            plural(changed_total, "changed file")
        ));
    } else {
        lines.push(format!("  Related ({basis}):"));
        let footer = !tests_union.is_empty();
        let warning_lines = warnings.len().min(2);
        let scope_lines = scope_wide.len().min(2);
        let mut room = MAX_LINES
            .saturating_sub(1)
            .saturating_sub(usize::from(footer))
            .saturating_sub(usize::from(data_tests > 0))
            .saturating_sub(warning_lines)
            .saturating_sub(scope_lines);
        let mut hidden = 0;
        for result in results {
            let summary = format!(
                "    {}: {}, {}, {}",
                short(&result.path),
                plural(result.tests_total.max(result.tests.len()), "test"),
                plural(
                    result.importers_total.max(result.importers.len()),
                    "importer"
                ),
                plural(result.docs.len(), "doc"),
            );
            let summary = if result.through_barrel > 0 {
                format!("{summary} (through a barrel)")
            } else {
                summary
            };
            let import_tests: Vec<String> = result
                .tests
                .iter()
                .zip(&result.test_ranks)
                .filter(|(_, rank)| **rank < 8)
                .map(|(test, _)| test.clone())
                .collect();
            let needs_tests = !import_tests.is_empty();
            let cost = 1 + usize::from(needs_tests);
            if result.tests.is_empty() && result.importers.is_empty() && result.docs.is_empty() {
                continue; // a deleted file; reported as a warning
            }
            if room < cost {
                hidden += 1;
                continue;
            }
            room -= cost;
            lines.push(summary);
            if needs_tests {
                lines.push(format!("      tests: {}", list(&import_tests, 2)));
            }
        }
        for result in warnings.iter().take(2) {
            let (verb, files) = if result.still_imported_by.is_empty() {
                ("read by", &result.still_read_by)
            } else {
                ("imported by", &result.still_imported_by)
            };
            lines.push(format!(
                "    Warning: {} is deleted but still {verb} {}: {}",
                short(result.from.as_deref().unwrap_or(&result.path)),
                plural(files.len(), "file"),
                list(files, 2),
            ));
        }
        for scope in scope_wide.iter().take(2) {
            lines.push(format!(
                "    Scope-wide: {} ({}) can affect all {} {} test(s) under {}, not listed",
                short(&scope.file),
                scope.kind.replace('_', " "),
                scope.tests_in_scope,
                scope.ecosystem,
                short(&scope.scope),
            ));
        }
        if data_tests > 0 {
            let top: Vec<String> = tests_union
                .iter()
                .zip(tests_union_reached)
                .filter(|(_, reached)| **reached != "import")
                .map(|(test, _)| test.clone())
                .collect();
            lines.push(format!(
                "  via data files: {} (top: {})",
                plural(data_tests, "test"),
                list(&top, 2)
            ));
        }
        if footer {
            let more = if hidden > 0 {
                format!("; {hidden} more changed file(s) in --json")
            } else {
                String::new()
            };
            lines.push(format!(
                "  All related tests ({tests_union_total}): aethyme graph related <path>... --json{more}"
            ));
        }
    }
    lines.truncate(MAX_LINES);

    let json = shrink_json(
        loaded,
        queried,
        changed_total,
        truncated,
        overlaid,
        partial,
        elapsed,
        &label,
    );
    Some(RelatedBlock {
        json,
        lines,
        tests: tests_union.to_vec(),
        tests_reached: tests_union_reached.clone(),
        steps: Vec::new(),
    })
}

#[allow(clippy::too_many_arguments)]
fn shrink_json(
    loaded: &LoadedMainGraph,
    queried: &Queried,
    changed_total: usize,
    truncated: bool,
    overlaid: usize,
    partial: Option<&str>,
    elapsed: Duration,
    label: &str,
) -> serde_json::Value {
    let Queried {
        results,
        unsupported,
        tests_union,
        tests_union_reached,
        tests_union_tiers,
        tests_union_total,
        scope_wide,
        ..
    } = queried;
    let build = |per_list: usize, files: usize, tests: usize, cut: bool| {
        let path_list = |paths: &[String]| json!({"count": paths.len(), "paths": paths.iter().take(per_list).collect::<Vec<_>>()});
        let changed: Vec<serde_json::Value> = results
            .iter()
            .take(files)
            .map(|result| {
                let mut entry = serde_json::Map::new();
                entry.insert("path".into(), result.path.clone().into());
                entry.insert("change".into(), result.change.unwrap_or("modified").into());
                if let Some(from) = &result.from {
                    entry.insert("from".into(), from.clone().into());
                }
                if !result.still_read_by.is_empty() {
                    entry.insert("still_read_by".into(), path_list(&result.still_read_by));
                }
                if !result.still_imported_by.is_empty() {
                    entry.insert(
                        "still_imported_by".into(),
                        path_list(&result.still_imported_by),
                    );
                }
                if let Some(scope) = &result.scope_wide {
                    entry.insert("scope_wide".into(), json!(scope));
                }
                if result.change != Some("deleted") {
                    let mut importers = path_list(&result.importers);
                    importers["count"] = json!(result.importers_total.max(result.importers.len()));
                    entry.insert("importers".into(), importers);
                    let mut tests = path_list(&result.tests);
                    tests["count"] = json!(result.tests_total.max(result.tests.len()));
                    tests["reached"] = json!(
                        result
                            .test_ranks
                            .iter()
                            .take(per_list)
                            .map(|rank| tier_name(*rank))
                            .collect::<Vec<_>>()
                    );
                    tests["in_diff"] = json!(
                        result
                            .tests_in_diff
                            .iter()
                            .take(per_list)
                            .collect::<Vec<_>>()
                    );
                    entry.insert("tests".into(), tests);
                    entry.insert("docs".into(), path_list(&result.docs));
                }
                serde_json::Value::Object(entry)
            })
            .collect();
        let mut union = path_list_n(tests_union, tests);
        union["count"] = json!(tests_union_total);
        union["reached"] = json!(tests_union_reached.iter().take(tests).collect::<Vec<_>>());
        union["by_reach"] = json!({
            "import": tests_union_tiers[0],
            "data": tests_union_tiers[1],
            "data_2hop": tests_union_tiers[2],
        });
        union["capped"] = json!(*tests_union_total > MAX_RELATED_PER_LIST);
        json!({
            "source": "main_import_map",
            "status": if partial.is_some() { "partial" } else { "complete" },
            "label": label,
            "graph_commit": loaded.graph.meta.commit,
            "commits_behind_default": loaded.commits_behind,
            "overlay_files": overlaid,
            "changed_files": changed_total,
            "changed": changed,
            "tests_union": union,
            "scope_wide": scope_wide.iter().take(per_list.max(2)).collect::<Vec<_>>(),
            "unsupported_changed": {
                "count": unsupported.len(),
                "paths": unsupported.iter().take(UNSUPPORTED_LISTED.min(per_list.max(1))).collect::<Vec<_>>(),
            },
            "truncated": cut || truncated || files < results.len(),
            "limits": {
                "changed": MAX_CHANGED,
                "paths_per_list": PATHS_PER_LIST,
                "tests_union": TESTS_UNION,
                "tests_per_list": MAX_RELATED_PER_LIST,
                "overlay_files": OVERLAY_CAP,
            },
            "elapsed_ms": elapsed.as_millis() as u64,
            "reason": partial,
        })
    };
    let mut files = MAX_CHANGED;
    let mut per_list = PATHS_PER_LIST;
    let mut tests = TESTS_UNION;
    loop {
        let value = build(per_list, files, tests, false);
        let size = serde_json::to_vec(&value).map_or(usize::MAX, |bytes| bytes.len());
        if size <= MAX_JSON_BYTES {
            return value;
        }
        if per_list > 2 {
            per_list = (per_list / 2).max(2);
        } else if files > 1 {
            files = (files / 2).max(1);
            tests = tests.min(10);
        } else if tests > 0 || per_list > 0 {
            per_list = 0;
            tests = 0;
        } else {
            let value = build(0, 0, 0, true);
            let size = serde_json::to_vec(&value).map_or(usize::MAX, |bytes| bytes.len());
            if size <= MAX_JSON_BYTES {
                return value;
            }
            // A single oversized unsupported path or reason: drop the free text.
            return json!({
                "source": "main_import_map",
                "status": if partial.is_some() { "partial" } else { "complete" },
                "label": label,
                "changed_files": changed_total,
                "truncated": true,
            });
        }
    }
}

fn path_list_n(paths: &[String], shown: usize) -> serde_json::Value {
    json!({"count": paths.len(), "paths": paths.iter().take(shown).collect::<Vec<_>>()})
}

#[cfg(test)]
mod tests;
