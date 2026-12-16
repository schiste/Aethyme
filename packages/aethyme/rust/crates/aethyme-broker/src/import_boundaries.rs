//! `[review.boundaries] forbid_imports`: imports a pull request *adds* across
//! a forbidden direction, read from the default branch's import map.
//!
//! `forbid_imports = [["frontend", "backend"]]` means a file in group
//! `frontend` must not import a file in group `backend`. The check:
//!
//! 1. loads the map of the default branch at commit G;
//! 2. patches it to the merge base M of the change (push-time overlay,
//!    [`overlay_to_head`]) and records, for every file the change adds,
//!    modifies or renames, which imports of the file's *old* path (a rename's
//!    source) were already forbidden, in which direction;
//! 3. patches the map from M to the pushed head H, so the answer is exact for H;
//! 4. reports the imports of those files at H that are in a forbidden
//!    direction and were **not** already forbidden in step 2.
//!
//! An edge is pre-existing only if the same `(from, target)` pair was already
//! forbidden in the same direction under the *old* path's groups. A file that
//! moves into a group therefore brings its imports with it: renaming
//! `shared/client.ts` (which imports `backend/db.ts`) to `frontend/client.ts`
//! adds a frontend to backend edge, because at `shared/client.ts` the same
//! import was not one.
//!
//! The baseline is the merge base, not the map's commit, so an import `main`
//! added after the map was built is not blamed on the change.
//!
//! Debt already on the default branch is never reported by the push check:
//! only imports this change adds. `boundary-check --report-existing`
//! ([`existing_imports`]) measures the debt.
//!
//! Counted as imports: `import`, `import type`, dynamic `import()`,
//! re-exports (a `export ... from` is an import of its source) and
//! function-local Python imports, Rust `mod x;` and `use`, and PHP `use` and
//! constant `require`/`include`. Not counted: mocks, Markdown links and
//! string literals naming data files. An import of a barrel is an import of the
//! barrel file; what the barrel re-exports is judged where the re-export is
//! written. An edge that reaches a forbidden group *through* a neutral or
//! `shared` barrel (`frontend -> shared/index.ts -> backend/db.ts`) is
//! therefore not attributed to the importer: the frontend file imports a
//! shared file, which is allowed, and the `shared` barrel is the file that
//! imports `backend`. Keep barrels that re-export a forbidden group out of
//! `shared`.
//!
//! # Unknown and unavailable
//!
//! The check can fail to answer for two different reasons, and they are not
//! treated alike.
//!
//! * `unknown`: the **change itself** prevents the check. It touches a
//!   resolution config (`tsconfig`, `package.json`, `Cargo.toml`, `composer.json`, a Python root marker),
//!   has more files than this check examines or the overlay can patch, or a
//!   candidate file at the head was too large to parse, had a specifier too
//!   long to keep, or nests too deeply to read. The author controls every one
//!   of these, so letting them through would make the check a thing a change
//!   can switch off. In `level = "error"` an `unknown` finding refuses the
//!   push like the group check refuses a change it cannot measure, and the
//!   same exemption (`Boundary-Exempt:` trailer or `exempt_labels` label)
//!   lifts it.
//! * `unavailable`: the **cache** could not answer. There is no map, the map
//!   trails the merge base by more files than the overlay patches, a
//!   resolution config differs between the map and the merge base because
//!   `main` changed it, or the work missed its deadline. The graph is a
//!   derived, host-local cache that is cold on a fresh machine and stale for a
//!   while after `main` moves; blocking on it would stop every push exactly
//!   when nothing is wrong, so even `error` lets the push through. The finding
//!   says it was not checked, so the gap is visible, never silent.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use aethyme_graph_indexer::import_map::{
    BlobReader, MAX_PARSE_BYTES, extract_refs_checked, lang_of,
};
use aethyme_graph_storage::main_graph::{EdgeKind, ImportMap, Lang};
use serde::{Deserialize, Serialize};

use crate::boundaries::{
    BoundaryEvidence, BoundaryExemption, BoundaryLevel, BoundaryPolicy, printable,
};
use crate::import_boundary_coverage::{LanguageScan, scan_languages, unsupported_warnings};
use crate::main_graph;
use crate::phase_telemetry;
use crate::push_related::{
    Change, OVERLAY_CAP, blob_sizes, diff_name_status, diff_raw, merge_base, overlay_to_head,
    tree_oids,
};

/// Stack of the check's worker thread: the parsers recurse per bracket level,
/// and the default thread stack is too small for the nesting they accept.
const WORKER_STACK_BYTES: usize = 64 * 1024 * 1024;

/// The check is dropped, and the finding is `unavailable`, past this. Unlike
/// the push's advisory related-files block (`push_related::DEADLINE`, 250 ms), this check
/// enforces: a missed deadline lets a violation through unseen, and the work
/// (merge base, two raw tree diffs, reading the candidates, two overlays) spans
/// several `git` children that a loaded host stretches past 250 ms.
pub const IMPORT_CHECK_DEADLINE: Duration = Duration::from_millis(2000);
/// Changed files examined; a larger change is `unknown`.
pub const MAX_CHANGED_EXAMINED: usize = 500;
/// New imports listed in a finding; the count is always complete.
pub const MAX_LISTED: usize = 50;

/// Whether an edge of this kind is an import for `forbid_imports`.
fn counts_as_import(kind: EdgeKind) -> bool {
    matches!(
        kind,
        EdgeKind::Import
            | EdgeKind::TypeImport
            | EdgeKind::Dynamic
            | EdgeKind::Reexport
            | EdgeKind::PyLocal
    )
}

fn kind_name(kind: EdgeKind) -> &'static str {
    match kind {
        EdgeKind::Import => "import",
        EdgeKind::TypeImport => "type_import",
        EdgeKind::Dynamic => "dynamic",
        EdgeKind::Reexport => "reexport",
        EdgeKind::PyLocal => "python_local",
        EdgeKind::Mock => "mock",
        EdgeKind::DocLink => "doc_link",
        EdgeKind::DataRef => "data_ref",
    }
}

/// One import across a forbidden direction.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ForbiddenImport {
    pub from: String,
    pub to: String,
    pub from_group: String,
    pub to_group: String,
    pub kind: String,
    /// The specifier as written in `from`.
    pub spec: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportCheckStatus {
    /// The change adds no forbidden import.
    Clean,
    /// The change adds at least one.
    Violations,
    /// The graph could not answer; see `unavailable_reason`. Never blocks.
    Unavailable,
    /// The change itself prevents the check; see `unknown_reason`. Error mode
    /// refuses it unless an exemption applies.
    Unknown,
}

impl ImportCheckStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Violations => "violations",
            Self::Unavailable => "unavailable",
            Self::Unknown => "unknown",
        }
    }
}

/// What the import check found for one change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportBoundaryFinding {
    pub status: ImportCheckStatus,
    pub level: BoundaryLevel,
    /// The configured `forbid_imports` directions, `[from, to]`.
    pub forbid: Vec<[String; 2]>,
    /// Newly added forbidden imports, sorted, at most [`MAX_LISTED`].
    pub new_imports: Vec<ForbiddenImport>,
    /// How many there are in all.
    pub new_import_count: usize,
    /// Why enforcement did not apply (same exemptions as the group check).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exemptions: Vec<BoundaryExemption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<String>,
    /// Why the change could not be checked, when `status` is `unknown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unknown_reason: Option<String>,
    /// The commit the map describes, and how far behind the default branch it
    /// is, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commits_behind: Option<u64>,
    /// Changed files whose imports were compared.
    pub files_examined: usize,
    /// What the map read of those files, per language.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub coverage: Vec<LanguageScan>,
    /// Rules the map cannot check, for languages it has no resolver for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

impl ImportBoundaryFinding {
    /// Error mode refuses a newly added forbidden import it saw, and a change
    /// it could not check because of the change itself, unless an exemption
    /// applies. `unavailable` (the cache could not answer) never refuses.
    pub fn refuses_in_error_mode(&self) -> bool {
        self.level == BoundaryLevel::Error && self.needs_exemption()
    }

    /// Whether the finding is worth showing at all.
    pub fn is_reportable(&self) -> bool {
        self.level != BoundaryLevel::Off
            && (self.status != ImportCheckStatus::Clean || !self.warnings.is_empty())
    }

    /// Whether the change adds a forbidden import, or cannot be checked
    /// because of itself, and nothing exempts it.
    pub fn needs_exemption(&self) -> bool {
        matches!(
            self.status,
            ImportCheckStatus::Violations | ImportCheckStatus::Unknown
        ) && self.exemptions.is_empty()
    }

    /// Record the exemptions that apply to a violation or an unknown.
    pub fn with_exemptions(mut self, policy: &BoundaryPolicy, evidence: &BoundaryEvidence) -> Self {
        if matches!(
            self.status,
            ImportCheckStatus::Violations | ImportCheckStatus::Unknown
        ) {
            self.exemptions = policy.exemptions(evidence);
        }
        self
    }

    pub fn summary_line(&self) -> String {
        let mut line = self.status_line();
        for warning in &self.warnings {
            line.push_str(&format!(" Warning: {}.", printable(warning)));
        }
        line
    }

    /// One line per language the map read: files scanned, imports, and how
    /// many of them resolved to no file of the repository.
    pub fn coverage_lines(&self) -> Vec<String> {
        coverage_lines(&self.coverage)
    }

    fn status_line(&self) -> String {
        match self.status {
            ImportCheckStatus::Clean => "No forbidden import is added.".to_string(),
            ImportCheckStatus::Unavailable => format!(
                "Forbidden imports were not checked: {}.",
                printable(self.unavailable_reason.as_deref().unwrap_or("unavailable"))
            ),
            ImportCheckStatus::Unknown => format!(
                "Forbidden imports could not be checked because of this change: {}.{}",
                printable(self.unknown_reason.as_deref().unwrap_or("unknown")),
                self.exemption_suffix()
            ),
            ImportCheckStatus::Violations => {
                let mut line = format!("{} forbidden import(s) added", self.new_import_count);
                if let Some(first) = self.new_imports.first() {
                    line.push_str(&format!(
                        " (e.g. `{}` imports `{}`: {} must not import {})",
                        printable(&first.from),
                        printable(&first.to),
                        printable(&first.from_group),
                        printable(&first.to_group)
                    ));
                }
                line.push_str(&self.exemption_suffix());
                line
            }
        }
    }

    fn exemption_suffix(&self) -> String {
        self.exemptions
            .iter()
            .map(|exemption| {
                format!(
                    " - exempt by {} `{}`",
                    printable(&exemption.source),
                    printable(&exemption.detail)
                )
            })
            .collect()
    }

    /// The message a refused push or a failed check prints.
    pub fn refusal_message(&self, policy: &BoundaryPolicy) -> String {
        let mut lines = Vec::new();
        if self.status == ImportCheckStatus::Unknown {
            lines.push(format!(
                "this change could not be checked against [review.boundaries] `forbid_imports` in \
                 error mode: {}.",
                printable(self.unknown_reason.as_deref().unwrap_or("unknown"))
            ));
            lines.push(
                "A change that touches a resolution config, is very large, or contains a file the \
                 import reader cannot fully read is refused rather than passed unchecked. Split \
                 it, or exempt it. To exempt this change,"
                    .to_string(),
            );
        } else {
            lines.push(format!(
                "this pull request adds {} import(s) across a [review.boundaries] `forbid_imports` direction:",
                self.new_import_count
            ));
            for import in &self.new_imports {
                lines.push(format!(
                    "  {} ({}) imports {} ({}) [{}: `{}`]",
                    printable(&import.from),
                    printable(&import.from_group),
                    printable(&import.to),
                    printable(&import.to_group),
                    printable(&import.kind),
                    printable(&import.spec)
                ));
            }
            if self.new_import_count > self.new_imports.len() {
                lines.push(format!(
                    "  ... and {} more",
                    self.new_import_count - self.new_imports.len()
                ));
            }
            lines.push(
                "Only imports this change adds are reported; imports already on the default branch are not."
                    .to_string(),
            );
            lines.push(
                "Move the shared code to a `shared` path, or invert the dependency. To exempt this change,"
                    .to_string(),
            );
        }
        let label = policy
            .exempt_labels
            .first()
            .map(|label| format!("label the pull request `{}`, or ", printable(label)))
            .unwrap_or_default();
        lines.push(format!(
            "{label}add a `Boundary-Exempt: <reason>` trailer to a commit; the exemption is recorded."
        ));
        lines.join("\n")
    }
}

fn unavailable(
    policy: &BoundaryPolicy,
    reason: String,
    map_commit: Option<String>,
    commits_behind: Option<u64>,
) -> ImportBoundaryFinding {
    ImportBoundaryFinding {
        status: ImportCheckStatus::Unavailable,
        level: policy.level,
        forbid: policy.forbid_imports.clone(),
        new_imports: Vec::new(),
        new_import_count: 0,
        exemptions: Vec::new(),
        unavailable_reason: Some(reason),
        unknown_reason: None,
        map_commit,
        commits_behind,
        files_examined: 0,
        coverage: Vec::new(),
        warnings: Vec::new(),
    }
}

fn unknown(
    policy: &BoundaryPolicy,
    reason: String,
    map_commit: Option<String>,
    commits_behind: Option<u64>,
) -> ImportBoundaryFinding {
    ImportBoundaryFinding {
        status: ImportCheckStatus::Unknown,
        unavailable_reason: None,
        unknown_reason: Some(reason),
        ..unavailable(policy, String::new(), map_commit, commits_behind)
    }
}

/// Why `compute_inner` stopped without an answer.
enum Stop {
    /// The cache could not answer; never blocks.
    Unavailable(String),
    /// The change prevents the check; refuses in error mode.
    Unknown(String),
}

impl From<String> for Stop {
    fn from(reason: String) -> Self {
        Self::Unavailable(reason)
    }
}

/// The forbidden directions an edge from `from` to `to` falls in, as
/// `(from_group, to_group)`. A path in `shared` has no groups, so an import of
/// or from shared code is never forbidden.
fn forbidden_pairs(policy: &BoundaryPolicy, from: &str, to: &str) -> Vec<(String, String)> {
    let from_groups = policy.groups_for(from);
    if from_groups.is_empty() {
        return Vec::new();
    }
    let to_groups = policy.groups_for(to);
    policy
        .forbid_imports
        .iter()
        .filter(|[a, b]| from_groups.contains(&a.as_str()) && to_groups.contains(&b.as_str()))
        .map(|[a, b]| (a.clone(), b.clone()))
        .collect()
}

/// The imports of `path` in `map`: `(target path, kind, spec)`.
fn imports_of(map: &ImportMap, path: &str) -> Vec<(String, EdgeKind, String)> {
    let Some(index) = map.file_index(path) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for reference in &map.files[index].refs {
        if !counts_as_import(reference.kind) {
            continue;
        }
        for target in &reference.targets {
            if let Some(file) = map.files.get(*target as usize) {
                found.push((file.path.clone(), reference.kind, reference.spec.clone()));
            }
        }
    }
    found
}

fn starts_a_forbidden_direction(policy: &BoundaryPolicy, path: &str) -> bool {
    let groups = policy.groups_for(path);
    policy
        .forbid_imports
        .iter()
        .any(|[from, _]| groups.contains(&from.as_str()))
}

/// Newly added forbidden imports of the change between the default branch and
/// `head`, under `deadline`. Never fails: the finding says when it could not
/// answer.
pub fn check_new_imports(
    main_root: &Path,
    base_ref: &str,
    head: &str,
    policy: &BoundaryPolicy,
    root_override: Option<PathBuf>,
    deadline: Duration,
) -> ImportBoundaryFinding {
    let _span = phase_telemetry::span("review_boundary_imports_check");
    let (sender, receiver) = mpsc::channel();
    // Recording is per thread: hand the command's recorder to the worker so
    // its spans and git children are counted where they happen.
    let recorder = phase_telemetry::active();
    let worker = {
        let (main_root, base_ref, head, policy) = (
            main_root.to_path_buf(),
            base_ref.to_string(),
            head.to_string(),
            policy.clone(),
        );
        std::thread::Builder::new()
            .name("boundary-imports".into())
            .stack_size(WORKER_STACK_BYTES)
            .spawn(move || {
                let _installed = recorder.map(phase_telemetry::install);
                let finding = compute(
                    &main_root,
                    &base_ref,
                    &head,
                    &policy,
                    root_override,
                    Instant::now() + deadline,
                );
                // The receiver is gone after a timeout; nothing to tell.
                sender.send(finding).ok();
            })
    };
    match worker {
        Err(error) => unavailable(
            policy,
            format!("cannot start the import check: {error}"),
            None,
            None,
        ),
        Ok(_) => match receiver.recv_timeout(deadline) {
            Ok(finding) => finding,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                phase_telemetry::add("review_boundary_imports_timeout", Duration::ZERO);
                unavailable(
                    policy,
                    format!("not ready within {} ms", deadline.as_millis()),
                    None,
                    None,
                )
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => unavailable(
                policy,
                "the import check stopped without an answer".into(),
                None,
                None,
            ),
        },
    }
}

/// Time one step into the command's telemetry, failing when the deadline has
/// passed before it starts.
fn timed<T>(
    name: &'static str,
    deadline: Instant,
    work: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    if Instant::now() >= deadline {
        return Err(format!("not ready in time (stopped before {name})"));
    }
    let started = Instant::now();
    let result = work();
    phase_telemetry::add(name, started.elapsed());
    result
}

fn compute(
    main_root: &Path,
    base_ref: &str,
    head: &str,
    policy: &BoundaryPolicy,
    root_override: Option<PathBuf>,
    deadline: Instant,
) -> ImportBoundaryFinding {
    let mut context: (Option<String>, Option<u64>) = (None, None);
    match compute_inner(
        main_root,
        base_ref,
        head,
        policy,
        root_override,
        deadline,
        &mut context,
    ) {
        Ok(finding) => finding,
        Err(Stop::Unavailable(reason)) => {
            phase_telemetry::add("review_boundary_imports_unavailable", Duration::ZERO);
            unavailable(policy, reason, context.0, context.1)
        }
        Err(Stop::Unknown(reason)) => {
            phase_telemetry::add("review_boundary_imports_unknown", Duration::ZERO);
            unknown(policy, reason, context.0, context.1)
        }
    }
}

/// Whether a path is parsed for imports at all.
fn is_parsed_for_imports(path: &str) -> bool {
    matches!(
        lang_of(path),
        Lang::TypeScript | Lang::JavaScript | Lang::Python | Lang::Rust | Lang::Php
    )
}

/// The candidate files whose imports at `head` the map cannot show in full: a
/// blob over the parse limit is listed but never read, a specifier over the
/// length limit is dropped, and a file nested past the parser's limit is
/// skipped. Each reads as "imports nothing", which would pass as clean.
fn unreadable_candidates(
    main_root: &Path,
    head: &str,
    paths: &[&str],
) -> Result<Vec<String>, String> {
    let parsed: Vec<&str> = paths
        .iter()
        .copied()
        .filter(|path| is_parsed_for_imports(path))
        .collect();
    if parsed.is_empty() {
        return Ok(Vec::new());
    }
    let found = tree_oids(main_root, head, &parsed)?;
    let oids: Vec<[u8; 20]> = found.iter().map(|(_, oid)| *oid).collect();
    let sizes = blob_sizes(main_root, &oids)?;
    let mut unreadable = Vec::new();
    let mut to_read: Vec<(&str, [u8; 20])> = Vec::new();
    for ((path, oid), size) in found.iter().zip(sizes) {
        if size > MAX_PARSE_BYTES {
            unreadable.push(path.clone());
        } else {
            to_read.push((path.as_str(), *oid));
        }
    }
    let mut reader = main_graph::CatFile::spawn(main_root)?;
    for chunk in to_read.chunks(128) {
        let oids: Vec<[u8; 20]> = chunk.iter().map(|(_, oid)| *oid).collect();
        for ((path, _), blob) in chunk.iter().zip(reader.read_blobs(&oids)?) {
            let (_, incomplete) = extract_refs_checked(path, lang_of(path), &blob);
            if incomplete {
                unreadable.push((*path).to_string());
            }
        }
    }
    unreadable.sort();
    Ok(unreadable)
}

/// The forbidden `(target, from group, to group)` edges `path` has in `map`.
fn forbidden_edges_of(
    policy: &BoundaryPolicy,
    map: &ImportMap,
    path: &str,
) -> BTreeSet<(String, String, String)> {
    imports_of(map, path)
        .into_iter()
        .flat_map(|(target, _, _)| {
            forbidden_pairs(policy, path, &target)
                .into_iter()
                .map(move |(from_group, to_group)| (target.clone(), from_group, to_group))
        })
        .collect()
}

fn compute_inner(
    main_root: &Path,
    base_ref: &str,
    head: &str,
    policy: &BoundaryPolicy,
    root_override: Option<PathBuf>,
    deadline: Instant,
    context: &mut (Option<String>, Option<u64>),
) -> Result<ImportBoundaryFinding, Stop> {
    let locator = timed("review_boundary_imports_resolve", deadline, || {
        main_graph::locate_in(main_root, root_override)
    })?;
    let loaded = timed("review_boundary_imports_load", deadline, || {
        main_graph::load_for(locator)
    })?
    .ok_or_else(|| {
        "no main import map has been built yet (`aethyme broker advanced main-graph build`)"
            .to_string()
    })?;
    let graph_commit = loaded.graph.meta.commit.clone();
    context.0 = Some(graph_commit.clone());
    context.1 = loaded.commits_behind;
    let base = merge_base(main_root, base_ref, head)
        .ok_or_else(|| format!("no merge base between {base_ref} and the pushed head"))?;
    let changed = timed("review_boundary_imports_diff", deadline, || {
        diff_name_status(main_root, &base, head)
    })?;

    // What the change itself prevents. The author controls every one of
    // these, so none may pass as "unavailable".
    if changed.len() > MAX_CHANGED_EXAMINED {
        return Err(Stop::Unknown(format!(
            "the change touches {} files, more than the {MAX_CHANGED_EXAMINED} this check examines",
            changed.len()
        )));
    }
    if changed.len() > OVERLAY_CAP {
        return Err(Stop::Unknown(format!(
            "the change touches {} files, more than the {OVERLAY_CAP} the import map can be \
             patched for",
            changed.len()
        )));
    }
    let touched_paths = || {
        changed.iter().flat_map(|(path, change)| {
            let source = match change {
                Change::Renamed { from } => Some(from.as_str()),
                _ => None,
            };
            std::iter::once(path.as_str()).chain(source)
        })
    };
    let touched: Vec<&str> = touched_paths().collect();
    if let Some(config) =
        crate::resolution_change::changed_resolution(main_root, &base, head, &touched)
    {
        return Err(Stop::Unknown(format!(
            "the change touches `{}`, a tsconfig, package.json, Cargo.toml, composer.json or Python root marker that \
             changes how every file resolves",
            printable(&config)
        )));
    }

    // Candidates: added, modified and renamed files whose group starts a
    // forbidden direction. Everything else cannot add a forbidden import.
    // Each carries the path whose imports at the merge base are its baseline:
    // itself, or a rename's source.
    let candidates: Vec<(&str, &str)> = changed
        .iter()
        .filter_map(|(path, change)| match change {
            Change::Deleted => None,
            Change::Renamed { from } => Some((path.as_str(), from.as_str())),
            Change::Added | Change::Modified => Some((path.as_str(), path.as_str())),
        })
        .filter(|(path, _)| starts_a_forbidden_direction(policy, path))
        .collect();
    let unreadable = timed("review_boundary_imports_readable", deadline, || {
        let paths: Vec<&str> = candidates.iter().map(|(path, _)| *path).collect();
        unreadable_candidates(main_root, head, &paths)
    })?;
    if !unreadable.is_empty() {
        let shown: Vec<String> = unreadable
            .iter()
            .take(3)
            .map(|path| format!("`{}`", printable(path)))
            .collect();
        return Err(Stop::Unknown(format!(
            "{} file(s) at the pushed head cannot be read in full (over {} bytes, a specifier \
             over the length limit, an include or class name computed at run time, or nested too deeply), e.g. {}",
            unreadable.len(),
            MAX_PARSE_BYTES,
            shown.join(", ")
        )));
    }

    // What the cache must cover: the map to the merge base, then the merge
    // base to the head.
    let (to_base, to_head) = timed("review_boundary_imports_raw", deadline, || {
        let to_base = if graph_commit == base {
            Vec::new()
        } else {
            diff_raw(main_root, &graph_commit, &base)?
        };
        let to_head = if base == head {
            Vec::new()
        } else {
            diff_raw(main_root, &base, head)?
        };
        Ok((to_base, to_head))
    })?;
    if to_head.len() > OVERLAY_CAP {
        return Err(Stop::Unknown(format!(
            "the change touches {} paths, more than the {OVERLAY_CAP} the import map can be \
             patched for",
            to_head.len()
        )));
    }
    let head_paths: Vec<&str> = to_head.iter().map(|entry| entry.path.as_str()).collect();
    if crate::resolution_change::changed_resolution(main_root, &base, head, &head_paths).is_some() {
        return Err(Stop::Unknown(
            "the change touches a tsconfig, package.json, Cargo.toml, composer.json or Python root marker that changes how \
             every file resolves"
                .into(),
        ));
    }
    if to_base.len() > OVERLAY_CAP {
        return Err(Stop::Unavailable(format!(
            "the map is {} files behind the merge base (limit {OVERLAY_CAP})",
            to_base.len()
        )));
    }
    let base_paths: Vec<&str> = to_base.iter().map(|entry| entry.path.as_str()).collect();
    if crate::resolution_change::changed_resolution(main_root, &graph_commit, &base, &base_paths)
        .is_some()
    {
        return Err(Stop::Unavailable(
            "a tsconfig, package.json, Cargo.toml, composer.json or Python root marker changed on the default branch since \
             the map was built"
                .into(),
        ));
    }

    // The map at the merge base: what the change started from.
    let base_map = if to_base.is_empty() {
        loaded.map
    } else {
        timed("review_boundary_imports_baseline", deadline, || {
            overlay_to_head(main_root, loaded.map, &to_base)
        })?
        .0
    };
    // What each candidate's old path already imported across a forbidden
    // direction, under the old path's groups.
    let baseline: BTreeMap<&str, BTreeSet<(String, String, String)>> = candidates
        .iter()
        .map(|(_, before)| (*before, forbidden_edges_of(policy, &base_map, before)))
        .collect();

    // The map at the pushed head.
    let head_map = if to_head.is_empty() {
        base_map
    } else {
        timed("review_boundary_imports_overlay", deadline, || {
            overlay_to_head(main_root, base_map, &to_head)
        })?
        .0
    };

    let mut new_imports: BTreeSet<ForbiddenImport> = BTreeSet::new();
    timed("review_boundary_imports_query", deadline, || {
        for (path, before) in &candidates {
            let known = &baseline[before];
            for (target, kind, spec) in imports_of(&head_map, path) {
                for (from_group, to_group) in forbidden_pairs(policy, path, &target) {
                    if known.contains(&(target.clone(), from_group.clone(), to_group.clone())) {
                        continue;
                    }
                    new_imports.insert(ForbiddenImport {
                        from: (*path).to_string(),
                        to: target.clone(),
                        from_group,
                        to_group,
                        kind: kind_name(kind).to_string(),
                        spec: spec.clone(),
                    });
                }
            }
        }
        Ok(())
    })?;

    let count = new_imports.len();
    let coverage = scan_languages(&head_map, candidates.iter().map(|(path, _)| *path));
    // A reference that should name a file of this repository and finds none
    // might be the import the rule forbids; the check cannot call it clean.
    let unresolved: usize = coverage.iter().map(|scan| scan.unresolved_local).sum();
    if count == 0 && unresolved > 0 {
        return Err(Stop::Unknown(format!(
            "{unresolved} import(s) in the changed files name something of this repository that \
             the import map cannot find (a missing module or include, a path outside the package, \
             or a root no manifest declares)"
        )));
    }
    Ok(ImportBoundaryFinding {
        status: if count == 0 {
            ImportCheckStatus::Clean
        } else {
            ImportCheckStatus::Violations
        },
        level: policy.level,
        forbid: policy.forbid_imports.clone(),
        new_imports: new_imports.into_iter().take(MAX_LISTED).collect(),
        new_import_count: count,
        exemptions: Vec::new(),
        unavailable_reason: None,
        unknown_reason: None,
        map_commit: Some(graph_commit),
        commits_behind: loaded.commits_behind,
        files_examined: candidates.len(),
        coverage,
        warnings: unsupported_warnings(policy, &head_map),
    })
}

/// Forbidden imports already on the default branch, from the map alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExistingImports {
    pub map_commit: String,
    pub commits_behind: Option<u64>,
    pub forbid: Vec<[String; 2]>,
    pub total: usize,
    /// Per direction, `from group -> to group`.
    pub directions: BTreeMap<String, usize>,
    /// The first [`MAX_LISTED`], sorted by source path.
    pub examples: Vec<ForbiddenImport>,
    /// What the map read of the files the rules examine, per language.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub coverage: Vec<LanguageScan>,
    /// Rules the map cannot check, for languages it has no resolver for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// The per-language coverage as text lines.
pub fn coverage_lines(coverage: &[LanguageScan]) -> Vec<String> {
    coverage
        .iter()
        .map(|scan| {
            format!(
                "{}: {} file(s) scanned, {} import(s), {} unresolved",
                scan.language, scan.files_scanned, scan.imports, scan.unresolved_imports
            )
        })
        .collect()
}

/// Measure the debt: every forbidden import in the current map.
pub fn existing_imports(
    main_root: &Path,
    policy: &BoundaryPolicy,
    root_override: Option<PathBuf>,
) -> Result<ExistingImports, String> {
    let _span = phase_telemetry::span("review_boundary_imports_existing");
    let locator = main_graph::locate_in(main_root, root_override)?;
    let loaded = main_graph::load_for(locator)?.ok_or_else(|| {
        "no main import map has been built yet (`aethyme broker advanced main-graph build`)"
            .to_string()
    })?;
    let mut total = 0usize;
    let mut directions: BTreeMap<String, usize> = BTreeMap::new();
    let mut examples = Vec::new();
    for file in &loaded.map.files {
        if !starts_a_forbidden_direction(policy, &file.path) {
            continue;
        }
        let mut seen: BTreeSet<ForbiddenImport> = BTreeSet::new();
        for (target, kind, spec) in imports_of(&loaded.map, &file.path) {
            for (from_group, to_group) in forbidden_pairs(policy, &file.path, &target) {
                seen.insert(ForbiddenImport {
                    from: file.path.clone(),
                    to: target.clone(),
                    from_group,
                    to_group,
                    kind: kind_name(kind).to_string(),
                    spec: spec.clone(),
                });
            }
        }
        for import in seen {
            total += 1;
            *directions
                .entry(format!("{} -> {}", import.from_group, import.to_group))
                .or_default() += 1;
            if examples.len() < MAX_LISTED {
                examples.push(import);
            }
        }
    }
    Ok(ExistingImports {
        map_commit: loaded.graph.meta.commit.clone(),
        commits_behind: loaded.commits_behind,
        forbid: policy.forbid_imports.clone(),
        total,
        directions,
        examples,
        coverage: scan_languages(
            &loaded.map,
            loaded
                .map
                .files
                .iter()
                .map(|file| file.path.as_str())
                .filter(|path| starts_a_forbidden_direction(policy, path)),
        ),
        warnings: unsupported_warnings(policy, &loaded.map),
    })
}

#[cfg(test)]
mod tests;
