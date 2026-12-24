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
use aethyme_graph_indexer::import_map::{
    BlobReader, MAX_PARSE_BYTES, extract_refs_checked, lang_of,
};
use aethyme_graph_storage::main_graph::{EdgeKind, ImportMap, Lang};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

mod candidates;
mod check;
mod existing;
mod finding;
mod names;
mod pairs;
mod refusal;
mod report_lines;
mod scan;
#[cfg(test)]
mod tests;

use candidates::forbidden_edges_of;
use candidates::unreadable_candidates;
pub use check::check_new_imports;
use check::timed;
pub use existing::coverage_lines;
pub use existing::existing_imports;
use names::counts_as_import;
use names::kind_name;
use pairs::forbidden_pairs;
use pairs::imports_of;
use pairs::starts_a_forbidden_direction;
use refusal::unavailable;
use refusal::unknown;
use scan::compute_inner;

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
