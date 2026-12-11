//! `[review.boundaries] forbid_imports`: imports a pull request *adds* across
//! a forbidden direction, read from the default branch's import map.
//!
//! `forbid_imports = [["frontend", "backend"]]` means a file in group
//! `frontend` must not import a file in group `backend`. The check:
//!
//! 1. loads the map of the default branch at commit G;
//! 2. records, for every file the change adds, modifies or renames, the files
//!    it imports in that map (a rename's source for a renamed file);
//! 3. patches the map from G to the pushed head H with push-time overlay
//!    ([`overlay_to_head`]), so the answer is exact for H;
//! 4. reports the imports of those files at H that are in a forbidden
//!    direction and were **not** in step 2.
//!
//! Debt already on the default branch is never reported by the push check:
//! only imports this change adds. `boundary-check --report-existing`
//! ([`existing_imports`]) measures the debt.
//!
//! Counted as imports: `import`, `import type`, dynamic `import()`,
//! re-exports (a `export ... from` is an import of its source) and
//! function-local Python imports. Not counted: mocks, Markdown links and
//! string literals naming data files. An import of a barrel is an import of the
//! barrel file; what the barrel re-exports is judged where the re-export is
//! written.
//!
//! # Unavailable data never blocks
//!
//! When the map is missing, trails the pushed head by more files than the
//! push overlay allows, a resolution config (`tsconfig`, `package.json`,
//! Python root marker) differs, the change is larger than this check
//! examines, or the work misses its deadline, the finding is `unavailable`
//! with the reason. Even `level = "error"` lets the push through. This is a
//! deliberate difference from the group check in [`crate::boundaries`], which
//! refuses a change it cannot measure: path classification is a pure function
//! of the diff and always possible, while the graph is a derived, host-local
//! cache that is cold on a fresh machine and stale for a while after main
//! moves. Blocking on it would stop every push exactly when nothing is wrong.
//! The finding says it was not checked, so the gap is visible, never silent.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use aethyme_graph_indexer::import_map::affects_resolution;
use aethyme_graph_storage::main_graph::{EdgeKind, ImportMap};
use serde::{Deserialize, Serialize};

use crate::boundaries::{BoundaryEvidence, BoundaryExemption, BoundaryLevel, BoundaryPolicy};
use crate::main_graph;
use crate::phase_telemetry;
use crate::push_related::{
    Change, DEADLINE, OVERLAY_CAP, RawChange, diff_name_status, diff_raw, merge_base,
    overlay_to_head,
};

/// The check is dropped, and the finding is `unavailable`, past this: the
/// same budget as the push's related-files block.
pub const IMPORT_CHECK_DEADLINE: Duration = DEADLINE;
/// Changed files examined; a larger change is `unavailable`.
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
}

impl ImportCheckStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Violations => "violations",
            Self::Unavailable => "unavailable",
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
    /// The commit the map describes, and how far behind the default branch it
    /// is, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commits_behind: Option<u64>,
    /// Changed files whose imports were compared.
    pub files_examined: usize,
}

impl ImportBoundaryFinding {
    /// Error mode refuses only on newly added forbidden imports it saw and
    /// that nothing exempts. `unavailable` never refuses.
    pub fn refuses_in_error_mode(&self) -> bool {
        self.level == BoundaryLevel::Error
            && self.status == ImportCheckStatus::Violations
            && self.exemptions.is_empty()
    }

    /// Whether the finding is worth showing at all.
    pub fn is_reportable(&self) -> bool {
        self.level != BoundaryLevel::Off && self.status != ImportCheckStatus::Clean
    }

    /// Whether the change adds a forbidden import nothing exempts.
    pub fn is_unexempted_violation(&self) -> bool {
        self.status == ImportCheckStatus::Violations && self.exemptions.is_empty()
    }

    /// Record the exemptions that apply to a violation.
    pub fn with_exemptions(mut self, policy: &BoundaryPolicy, evidence: &BoundaryEvidence) -> Self {
        if self.status == ImportCheckStatus::Violations {
            self.exemptions = policy.exemptions(evidence);
        }
        self
    }

    pub fn summary_line(&self) -> String {
        match self.status {
            ImportCheckStatus::Clean => "No forbidden import is added.".to_string(),
            ImportCheckStatus::Unavailable => format!(
                "Forbidden imports were not checked: {}.",
                self.unavailable_reason.as_deref().unwrap_or("unavailable")
            ),
            ImportCheckStatus::Violations => {
                let mut line = format!("{} forbidden import(s) added", self.new_import_count);
                if let Some(first) = self.new_imports.first() {
                    line.push_str(&format!(
                        " (e.g. `{}` imports `{}`: {} must not import {})",
                        first.from, first.to, first.from_group, first.to_group
                    ));
                }
                for exemption in &self.exemptions {
                    line.push_str(&format!(
                        " - exempt by {} `{}`",
                        exemption.source, exemption.detail
                    ));
                }
                line
            }
        }
    }

    /// The message a refused push or a failed check prints.
    pub fn refusal_message(&self, policy: &BoundaryPolicy) -> String {
        let mut lines = vec![format!(
            "this pull request adds {} import(s) across a [review.boundaries] `forbid_imports` direction:",
            self.new_import_count
        )];
        for import in &self.new_imports {
            lines.push(format!(
                "  {} ({}) imports {} ({}) [{}: `{}`]",
                import.from,
                import.from_group,
                import.to,
                import.to_group,
                import.kind,
                import.spec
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
        let label = policy
            .exempt_labels
            .first()
            .map(|label| format!("label the pull request `{label}`, or "))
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
        map_commit,
        commits_behind,
        files_examined: 0,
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
        Err(reason) => {
            phase_telemetry::add("review_boundary_imports_unavailable", Duration::ZERO);
            unavailable(policy, reason, context.0, context.1)
        }
    }
}

fn compute_inner(
    main_root: &Path,
    base_ref: &str,
    head: &str,
    policy: &BoundaryPolicy,
    root_override: Option<PathBuf>,
    deadline: Instant,
    context: &mut (Option<String>, Option<u64>),
) -> Result<ImportBoundaryFinding, String> {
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
    let (changed, raw) = timed("review_boundary_imports_diff", deadline, || {
        let changed = diff_name_status(main_root, &base, head)?;
        let raw = if graph_commit == head {
            Vec::new()
        } else {
            diff_raw(main_root, &graph_commit, head)?
        };
        Ok((changed, raw))
    })?;
    if changed.len() > MAX_CHANGED_EXAMINED {
        return Err(format!(
            "the change touches {} files, more than the {MAX_CHANGED_EXAMINED} this check examines",
            changed.len()
        ));
    }
    if raw.len() > OVERLAY_CAP {
        return Err(format!(
            "the map is {} files behind the pushed head (limit {OVERLAY_CAP})",
            raw.len()
        ));
    }
    if raw
        .iter()
        .map(RawChange::path)
        .chain(changed.iter().map(|(path, _)| path.as_str()))
        .any(affects_resolution)
    {
        return Err("a tsconfig, package.json or Python root marker differs from the map".into());
    }

    // Candidates: added, modified and renamed files whose group starts a
    // forbidden direction. Everything else cannot add a forbidden import.
    // Each carries the path whose imports in the map are its baseline: itself,
    // or a rename's source.
    let candidates: Vec<(&str, &str)> = changed
        .iter()
        .filter_map(|(path, change)| match change {
            Change::Deleted => None,
            Change::Renamed { from } => Some((path.as_str(), from.as_str())),
            Change::Added | Change::Modified => Some((path.as_str(), path.as_str())),
        })
        .filter(|(path, _)| starts_a_forbidden_direction(policy, path))
        .collect();

    // What each candidate imports on the default branch.
    let baseline: BTreeMap<&str, BTreeSet<String>> = candidates
        .iter()
        .map(|(_, before)| {
            (
                *before,
                imports_of(&loaded.map, before)
                    .into_iter()
                    .map(|(target, _, _)| target)
                    .collect(),
            )
        })
        .collect();

    // The map at the pushed head.
    let head_map = if raw.is_empty() {
        loaded.map
    } else {
        timed("review_boundary_imports_overlay", deadline, || {
            overlay_to_head(main_root, head, loaded.map, &raw)
        })?
        .0
    };

    let mut new_imports: BTreeSet<ForbiddenImport> = BTreeSet::new();
    timed("review_boundary_imports_query", deadline, || {
        for (path, before) in &candidates {
            let known = &baseline[before];
            for (target, kind, spec) in imports_of(&head_map, path) {
                if known.contains(&target) {
                    continue;
                }
                for (from_group, to_group) in forbidden_pairs(policy, path, &target) {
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
        map_commit: Some(graph_commit),
        commits_behind: loaded.commits_behind,
        files_examined: candidates.len(),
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
    })
}

#[cfg(test)]
mod tests;
