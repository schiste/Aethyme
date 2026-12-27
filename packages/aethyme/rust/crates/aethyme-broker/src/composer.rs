//! A provisional composer over retained contributions (L4, #664; plan v3
//! §7.2-7.4).
//!
//! [`compose`] builds one candidate from an accepted baseline and a selection
//! of contributions the archive retained (#657, #658), following plan §7.3
//! steps 1-5:
//!
//! 1. **Retain.** Every input is read from the archive, never a worktree:
//!    the lineage record is re-hashed and every manifest and blob is checked
//!    against its digest. An input that is not retained, or known by id
//!    only, is `missing_input`. The baseline commit is retained first, read
//!    from Git exactly as capture reads it.
//! 2. **Close dependencies.** Two revisions of one contribution are
//!    `competing_revisions`, as is a requirement satisfied only by another
//!    revision of it, or a synthesized result selected beside one of its
//!    constituents. A requirement, or an atomic group member, that is not
//!    selected is `missing_input`; a cycle is `dependency_cycle`.
//! 3. **Normalize lineage.** A contribution applies only its own change from
//!    base to result. Its base is the baseline or accepted history the
//!    baseline descends from, or exactly the result of another selected
//!    contribution (which then goes first). The result of a known but
//!    unselected contribution is `missing_input`; anything else is
//!    `unknown_base`. A contribution delivered twice, by name or by lineage,
//!    applies once.
//! 4. **Freeze the order.** Topological, then the order of first delivery.
//!    The order, the profile, the engine version and every input digest go
//!    into a composition recipe record.
//! 5. **Build.** Starting from the baseline, each contribution's change is
//!    applied to the accumulator, path by path, with the three-way inputs
//!    `(base, accumulator, result)`. A contribution applies atomically: one
//!    conflicting path and none of its paths apply.
//!
//! The only profile is [`PROVISIONAL_TEXT_PROFILE`]: a line merge by `git
//! merge-file`, standing in until E1 (#650) selects a structural engine
//! (D04). Its limits are reported, never smoothed over: deleting and
//! modifying one path, adding one path twice, changing one mode two ways,
//! any concurrent change to a binary file or symlink, and a file left where
//! a directory is needed are conflicts. So is a concurrent change to a file
//! one side deleted **a twinned run** from (`ambiguous_anchor`: which copy
//! went is the diff's guess, and a line merge would put the other change
//! on the copy that stayed, silently) or **moved a unique block** within
//! (`moved_block`: a line merge cannot carry the edit along). Those two are
//! the profile's own limits; both sides of every step are checked, so the
//! outcome does not depend on delivery order.
//!
//! The candidate is written as Git objects only (no ref moves), retained in
//! the archive, and returned as a [`Candidate`] through the #663 boundary.
//! It is **unverified**: a clean text merge is not behavior. Verification,
//! resolution requests (#665) and acceptance are separate steps, and the
//! composer has no canonical write capability. Retained candidates have no
//! retention root yet, so reclamation (#659) may remove them; keeping one is
//! the acceptance step's job.
//!
//! [`recompose_without`] forms "X without B" from X's retained
//! constituents (§7.4), or refuses with `inseparable_selection`; it never
//! relabels X.
//!
//! See `docs/architecture/local-v3-l4-composer.md`.

use crate::collaboration_archive::{
    self, ArchiveError, CommitOid, ObjectDigest, RetainedContribution, RetainedSnapshot,
};
use crate::collaboration_state::CollaborationStore;
use crate::composition::{
    Candidate, CandidateInput, CompositionConflict, CompositionMode, CompositionOutcome,
    ConflictReason, Producer, Refusal,
};
use aethyme_contracts::experimental_v0::canonical_json::{Object, Value};
use aethyme_contracts::experimental_v0::{
    EntryKind, FieldKind, FieldSpec, Record, RecordId, RecordSchema, SourceEntry, SourceSnapshot,
    SourceSnapshotId,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use structural::{MergeMethod, MergeObservation, MergirafEngine};

mod accepted;
mod assembly;
mod candidate;
mod canonical;
mod catalog;
mod conflict_links;
mod conflict_request;
mod entry;
mod errors;
mod file_merge;
mod generation;
mod generation_checks;
mod git;
mod guarded;
mod guards;
mod objects;
mod observations;
mod path_merge;
mod planning;
mod profile;
mod reader;
mod reader_merge;
mod recipe;
mod recompose;
#[cfg(test)]
#[path = "composer/revision_tests.rs"]
mod revision_tests;
mod seeded_plan;
mod selection;
pub mod structural;
mod synthesized;
mod trees;

#[cfg(test)]
pub(crate) use accepted::compose_after_accepted;
pub(crate) use accepted::compose_after_accepted_with_candidate_retainer;
pub(crate) use accepted::compose_after_accepted_with_candidate_retainer_and_revisions;
use assembly::build;
pub(crate) use candidate::materialize_candidate;
use canonical::integer;
use canonical::object;
use canonical::text;
use catalog::catalog;
use catalog::compose_inner;
use catalog::depends_on;
use conflict_links::parse_sha256_object_digest;
use conflict_links::validate_current_blocked_conflict_wave;
use conflict_links::validate_current_conflict_result;
use conflict_links::validate_current_conflict_wave_links;
use conflict_request::composition_request_from_conflict_plan;
use conflict_request::validate_conflict_profile_pins;
pub use entry::compose;
pub(crate) use entry::compose_with_candidate_retainer;
pub(crate) use entry::compose_with_candidate_retainer_and_revisions;
use errors::field;
use errors::io;
use errors::refused;
use file_merge::git_version;
use file_merge::merge_file;
pub(crate) use generation::generation_checkout;
use generation::generation_files;
pub(crate) use generation_checks::generation_metadata_digest;
pub(crate) use generation_checks::verify_generation_checkout;
use git::repo_git;
use git::repo_git_env;
use git::run;
use guarded::compose_inner_under_archive_guard;
#[cfg(test)]
use guarded::validate_revision_bindings;
use guards::deletes_a_twin;
use guards::moves_a_block;
pub(crate) use objects::blob;
use objects::is_ancestor;
pub(crate) use objects::retain_commit;
pub(crate) use objects::snapshot_entries;
pub(crate) use observations::expected_seeded_conflict_metadata;
use observations::merge_observation_record;
use observations::seeded_conflict_record;
use path_merge::apply_path;
#[cfg(test)]
use path_merge::is_binary;
use planning::plan;
pub use profile::compose_structural;
pub(crate) use profile::provisional_text_profile_pins;
pub use recipe::read_recipe;
#[cfg(test)]
use recipe::recipe_order_entry;
use recipe::recipe_record;
pub use recompose::recompose_structural_without;
pub use recompose::recompose_without;
use recompose::retained_of;
use seeded_plan::validate_seeded_plan;
pub(crate) use selection::validate_retained_selection;
pub(crate) use synthesized::compose_after_synthesized_conflict;
use trees::materialize;
use trees::materialize_tree;
use trees::text_of;

/// The provisional profile: sequential three-way line merges by
/// `git merge-file`, with the limits in the module documentation.
pub const PROVISIONAL_TEXT_PROFILE: &str = "aethyme.compose.git-merge-file/provisional-v0";

/// Immutable text-engine pins captured when Local freezes a conflict source.
/// Candidate recipes continue to record the same values in their recipe body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProvisionalTextProfilePins {
    pub(crate) profile: String,
    pub(crate) engine: String,
    pub(crate) version: String,
    pub(crate) diff: String,
    pub(crate) move_window: usize,
}

struct MergeProfile<'a> {
    engine: Option<&'a MergirafEngine>,
    observations: Vec<MergeObservation>,
    text_merges: usize,
    accepted_baseline: Option<AcceptedBaseline>,
}

struct AcceptedBaseline {
    completion: RecordId,
    members: Vec<String>,
    lineages: BTreeSet<RecordId>,
}

/// The opt-in external profile and its actual merge observations, including
/// refused/conflicting attempts. Default text composition remains unchanged.
pub struct StructuralComposition {
    pub composition: Composition,
    pub observations: Vec<MergeObservation>,
}

/// Where a composer candidate's baseline came from.
pub const COMPOSER_BASELINE_SOURCE: &str = "retained";

pub const COMPOSITION_RECIPE_SCHEMA_NAME: &str = "aethyme.composition-recipe/experimental-v0";

pub(crate) const SEEDED_CONFLICT_RECIPE_SCHEMA_NAME: &str =
    "aethyme.seeded-conflict-composition/experimental-v1";

/// Consecutive non-blank lines (whitespace-insensitive) that must leave one
/// place and reappear in another for a change to count as moving a block.
const MOVE_WINDOW: usize = 3;

/// The line diff the profile's own rules use. A test keeps the version in
/// step with Cargo.lock.
const DIFF_ENGINE: &str = "similar 3.2.1 (Myers, lines)";

/// How one candidate was composed: enough to reproduce it from the archive.
pub static COMPOSITION_RECIPE_SCHEMA: RecordSchema = RecordSchema {
    name: COMPOSITION_RECIPE_SCHEMA_NAME,
    fields: &[
        field("profile", FieldKind::String, true),
        field("engine", FieldKind::Opaque, true),
        field("baseline", FieldKind::String, true),
        field("baseline_commit", FieldKind::String, true),
        field("candidate", FieldKind::String, true),
        field("candidate_commit", FieldKind::String, true),
        field("order", FieldKind::Opaque, true),
        field("deliveries", FieldKind::Integer, true),
        field("budget", FieldKind::Opaque, true),
        field("recomposition", FieldKind::Opaque, false),
        FieldSpec {
            name: "accepted_baseline",
            kind: FieldKind::Opaque,
            required: false,
            capability: Some("accepted-baseline-v1"),
        },
        FieldSpec {
            name: "seeded_conflict",
            kind: FieldKind::Opaque,
            required: false,
            capability: Some("seeded-conflict-v1"),
        },
    ],
    capabilities: &["accepted-baseline-v1", "seeded-conflict-v1"],
};

/// One contribution the caller knows about, by its lineage record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContributionSpec {
    /// The caller's name for it; requirements and deliveries use it.
    pub id: String,
    /// Its lineage record, or `None` when the caller knows the contribution
    /// exists but holds no record of it: it is not retained either way.
    pub lineage: Option<RecordId>,
    /// Contributions this one needs in the same candidate.
    pub requires: Vec<String>,
    /// Contributions sharing a group are accepted together or not at all.
    pub atomic_group: Option<String>,
    /// The contribution this one revises: both cannot be selected.
    pub revision_of: Option<String>,
    /// For a synthesized result, the contributions it was synthesized from.
    pub derived_from: Vec<String>,
}

/// Objective limits on one composition. Exceeding one is
/// `budget_exhausted`, never a partial candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompositionBudget {
    pub max_contributions: usize,
    /// Paths a contribution's change touches, summed over contributions.
    pub max_paths: usize,
    /// Source bytes read from the archive.
    pub max_bytes: u64,
    /// Three-way line merges run.
    pub max_merges: usize,
}

impl Default for CompositionBudget {
    fn default() -> Self {
        Self {
            max_contributions: 64,
            max_paths: 10_000,
            max_bytes: 256 * 1024 * 1024,
            max_merges: 1_000,
        }
    }
}

/// What a composition consumed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BudgetUsage {
    pub contributions: usize,
    pub paths: usize,
    pub bytes: u64,
    pub merges: usize,
}

/// One composition: a baseline, the known contributions, and which of them
/// to deliver, in policy order. Repeats in `deliveries` apply once.
#[derive(Debug, Clone)]
pub struct CompositionRequest {
    /// The accepted commit to build on. The composer retains its snapshot,
    /// read and verified from Git as capture reads it.
    pub baseline: CommitOid,
    /// Accepted history the baseline descends from. A contribution based
    /// on one of these applies its change three-way onto the baseline.
    pub accepted: Vec<CommitOid>,
    pub catalog: Vec<ContributionSpec>,
    pub deliveries: Vec<String>,
    pub budget: CompositionBudget,
}

/// "`from` without `remove`, plus `keep`" (§7.4).
#[derive(Debug, Clone)]
pub struct Subtraction {
    pub from: String,
    pub remove: Vec<String>,
    pub keep: Vec<String>,
}

/// The result of one composition.
#[derive(Debug, Clone)]
pub struct Composition {
    pub outcome: CompositionOutcome,
    /// The recipe record, for a candidate only.
    pub recipe: Option<RecipeRef>,
    /// Contribution IDs in application order, once planning succeeded.
    pub order: Vec<String>,
    pub usage: BudgetUsage,
}

/// Where a composition's recipe record is.
#[derive(Debug, Clone)]
pub struct RecipeRef {
    pub id: RecordId,
    /// The archive object holding the record's canonical bytes.
    pub object: ObjectDigest,
}

#[derive(Debug, thiserror::Error)]
pub enum ComposeError {
    #[error(transparent)]
    Archive(#[from] ArchiveError),
    #[error("{0}")]
    InvalidRequest(String),
    #[error("engine budget: {0}")]
    EngineBudget(String),
    #[error("git: {0}")]
    Git(String),
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("candidate commit {commit} names {observed}, but the composition is {expected}")]
    SubjectMismatch {
        commit: String,
        expected: String,
        observed: String,
    },
    #[error("candidate retention: {0}")]
    CandidateRetention(String),
}

pub(crate) type Entries = BTreeMap<Vec<u8>, (EntryKind, [u8; 32])>;

struct Refused(Refusal, String);

#[derive(Clone, Copy)]
struct CompositionInputs<'a> {
    deliveries: &'a [String],
    recomposition: Option<&'a Subtraction>,
    revision_bindings: Option<&'a BTreeMap<String, RecordId>>,
    seeded_conflict: Option<&'a SeededConflict<'a>>,
}

/// A strict resolver result used only as the unverified initial state for an
/// exact, frozen suffix recomposition. It never enters `Baseline::accepted`.
#[derive(Debug, Clone, Copy)]
struct SeededConflict<'a> {
    binding: &'a crate::local_wave::CurrentConflictRequestBinding,
    result: &'a crate::resolution::RecordRef,
    synthesis: &'a crate::resolution::UnverifiedSynthesis,
    prefix_len: usize,
}

struct SeededConflictArtifacts<'a> {
    binding: &'a crate::local_wave::CurrentConflictRequestBinding,
    result: &'a crate::resolution::RecordRef,
    synthesis: &'a crate::resolution::UnverifiedSynthesis,
    candidate: &'a Candidate,
    recipe: &'a RecipeRef,
}

pub(crate) type CandidateRetainer<'a> = dyn FnMut(
        &mut CollaborationStore,
        &Candidate,
        &RecipeRef,
        &crate::collaboration_gc::ArchiveUse,
    ) -> Result<(), ComposeError>
    + 'a;

enum Built {
    Candidate(Candidate, Plan),
    Other(CompositionOutcome),
}

struct Planned {
    spec: ContributionSpec,
    retained: RetainedContribution,
}

struct Plan {
    baseline: RetainedSnapshot,
    steps: Vec<Planned>,
    coupled: Vec<Vec<String>>,
}

/// The baseline, retained, and the snapshots of accepted history.
struct Baseline {
    retained: RetainedSnapshot,
    accepted: Vec<SourceSnapshotId>,
}

/// Validate an archived target with the same revision, atomic group, and
/// source-lineage rules as composition. This never invokes Git or writes a
/// recipe, candidate, or ref. Accepted history is absent unless explicitly
/// represented by the target's baseline or selected contributions.
pub(crate) type RetainedSelection = Result<Vec<Vec<String>>, (Refusal, String)>;

struct BuildInputs<'a> {
    store: &'a CollaborationStore,
    repo: &'a Path,
    request: &'a CompositionRequest,
    baseline: &'a Baseline,
    deliveries: &'a [String],
    seeded_conflict: Option<&'a SeededConflict<'a>>,
}

// ---------------------------------------------------------------- planning

// ----------------------------------------------------------------- reading

/// Blob bytes kept in memory at once; past this the cache starts over and
/// later reads go back to the archive.
const CACHE_LIMIT: u64 = 64 * 1024 * 1024;

struct Reader<'a> {
    store: &'a CollaborationStore,
    cache: HashMap<[u8; 32], Vec<u8>>,
    cached_bytes: u64,
    /// Blobs already counted in `bytes`.
    charged: HashSet<[u8; 32]>,
    manifests: HashMap<SourceSnapshotId, Entries>,
    /// Manifest bytes read plus the size of every distinct blob read,
    /// merged or staged into the candidate.
    bytes: u64,
}

// ---------------------------------------------------------------- applying

pub(crate) type Entry = (EntryKind, [u8; 32]);

struct PathMerge<'a, 'engine> {
    scratch: &'a Path,
    path: &'a [u8],
    profile: &'a mut MergeProfile<'engine>,
}

// ------------------------------------------------- shared with resolution

// ------------------------------------------------------------ materializing

// ------------------------------------------------------------------ recipe

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_observations_do_not_depend_on_diagnostic_timing() {
        let first = MergeObservation {
            path: "component.html".into(),
            method: MergeMethod::FullyStructured,
            timed_fallback: false,
            exit_code: Some(0),
            base_sha256: "a".repeat(64),
            current_sha256: "b".repeat(64),
            result_sha256: "c".repeat(64),
            output_sha256: "d".repeat(64),
            diagnostic_sha256: "e".repeat(64),
            diagnostic: "merge took 1ms".into(),
        };
        let mut second = first.clone();
        second.diagnostic_sha256 = "f".repeat(64);
        second.diagnostic = "merge took 2ms".into();
        assert_eq!(
            merge_observation_record(&first),
            merge_observation_record(&second)
        );
        second.output_sha256 = "0".repeat(64);
        assert_ne!(
            merge_observation_record(&first),
            merge_observation_record(&second)
        );
    }

    #[test]
    fn a_block_moved_elsewhere_is_a_move_even_reindented() {
        let base = "a\nb\nc\nd\ne\nf\n";
        let side = "a\n    d\n    e\n    f\nb\nc\n";
        assert!(moves_a_block(base.as_bytes(), side.as_bytes()));
    }

    #[test]
    fn edits_insertions_and_deletions_are_not_moves() {
        let base = "a\nb\nc\nd\ne\n";
        for side in [
            "a\nB\nc\nd\ne\n",
            "a\nb\nc\nd\ne\nf\ng\nh\n",
            "a\ne\n",
            "x\ny\nz\na\nb\nc\nd\ne\n",
        ] {
            assert!(!moves_a_block(base.as_bytes(), side.as_bytes()), "{side:?}");
        }
    }

    #[test]
    fn re_adding_fewer_lines_than_the_window_is_not_a_move() {
        let base = "<ul>\n  <li>one</li>\n</ul>\n<p>text</p>\n";
        let side = "<p>text</p>\n<ul>\n  <li>two</li>\n</ul>\n";
        assert!(!moves_a_block(base.as_bytes(), side.as_bytes()));
    }

    #[test]
    fn blank_lines_do_not_split_or_pad_a_moved_block() {
        // The diff keeps the longer run p..u and moves a, b, (blank), c.
        let base = "p\nq\nr\ns\nt\nu\na\nb\n\nc\n";
        let side = "a\nb\n\nc\np\nq\nr\ns\nt\nu\n";
        assert!(moves_a_block(base.as_bytes(), side.as_bytes()));
    }

    #[test]
    fn deleting_one_of_two_identical_runs_is_ambiguous() {
        let base =
            "<ul>\n  <li>tip</li>\n  <li>more</li>\n  <li>tip</li>\n  <li>more</li>\n</ul>\n";
        let side = "<ul>\n  <li>tip</li>\n  <li>more</li>\n</ul>\n";
        assert!(deletes_a_twin(base.as_bytes(), side.as_bytes()));
        // Indentation does not make a copy distinct.
        let indented = "<ul>\n  <li>tip</li>\n  <li>more</li>\n      <li>tip</li>\n      <li>more</li>\n</ul>\n";
        assert!(deletes_a_twin(indented.as_bytes(), side.as_bytes()));
    }

    #[test]
    fn deleting_a_unique_run_or_changing_a_twin_is_not_ambiguous() {
        let base = "a\nb\nc\nb\nd\n";
        // A unique line goes.
        assert!(!deletes_a_twin(base.as_bytes(), b"a\nb\nb\nd\n"));
        // A twin is changed in place, not deleted.
        assert!(!deletes_a_twin(base.as_bytes(), b"a\nB\nc\nb\nd\n"));
        // Only a blank line goes.
        assert!(!deletes_a_twin(b"a\n\nb\n\nc\n", b"a\nb\n\nc\n"));
    }

    #[test]
    fn the_recorded_diff_engine_is_the_locked_version() {
        let lock = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock"),
        )
        .unwrap();
        let version = lock
            .split("[[package]]")
            .find(|package| package.contains("name = \"similar\""))
            .and_then(|package| {
                package
                    .lines()
                    .find_map(|line| line.strip_prefix("version = \""))
                    .map(|rest| rest.trim_end_matches('"').to_string())
            })
            .expect("similar is locked");
        assert!(
            DIFF_ENGINE.starts_with(&format!("similar {version} ")),
            "{DIFF_ENGINE} vs locked {version}"
        );
    }

    #[test]
    fn binary_is_git_s_nul_test() {
        assert!(is_binary(b"abc\0def"));
        assert!(!is_binary(b"plain text\n"));
        let mut late = vec![b'a'; 8000];
        late.push(0);
        assert!(!is_binary(&late));
    }
    #[test]
    #[cfg(unix)]
    fn unsupported_grammar_never_dispatches_the_structural_tool() {
        use std::os::unix::fs::PermissionsExt;
        let f = crate::local_target::tests::Fixture::new();
        let root = tempfile::tempdir().unwrap();
        let tool = root.path().join("control");
        let bytes=b"#!/bin/sh\nif [ \"$1\" = --version ]; then printf 'mergiraf 0.19.1\\n'; exit 0; fi\nprintf 'Selected best merge: fully_structured\\n' >&2\nprintf 'wrong-control-output\\n'\n";
        std::fs::write(&tool, bytes).unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
        let hash = ObjectDigest::of(bytes).hex();
        let engine = MergirafEngine::pin(&tool, &hash).unwrap();
        let mut profile = MergeProfile {
            engine: Some(&engine),
            observations: Vec::new(),
            text_merges: 0,
            accepted_baseline: None,
        };
        let mut reader = Reader {
            store: &f.store,
            cache: HashMap::new(),
            cached_bytes: 0,
            charged: HashSet::new(),
            manifests: HashMap::new(),
            bytes: 0,
        };
        let entry = |bytes: &[u8]| {
            Some((
                EntryKind::Regular,
                collaboration_archive::put_object(&f.store, bytes)
                    .unwrap()
                    .raw(),
            ))
        };
        let request = CompositionRequest {
            baseline: f.a.base.commit.clone(),
            accepted: vec![],
            catalog: vec![],
            deliveries: vec![],
            budget: Default::default(),
        };
        let mut usage = BudgetUsage::default();
        let merged = apply_path(
            &mut reader,
            PathMerge {
                scratch: root.path(),
                path: b"source.rs",
                profile: &mut profile,
            },
            entry(b"alpha\nbeta\ngamma\ndelta\nomega\n"),
            entry(b"ALPHA\nbeta\ngamma\ndelta\nomega\n"),
            entry(b"alpha\nbeta\ngamma\ndelta\nOMEGA\n"),
            &mut usage,
            &request,
        )
        .unwrap()
        .unwrap_or_else(|error| panic!("control merge refused: {}", error.1))
        .unwrap()
        .unwrap();
        assert_eq!(
            reader.blob(&merged.1).unwrap(),
            b"ALPHA\nbeta\ngamma\ndelta\nOMEGA\n",
            "unsupported grammar uses exact text merge"
        );
        assert!(
            profile.observations.is_empty(),
            "unsupported grammar must never dispatch external engine"
        );
        assert_eq!(profile.text_merges, 1);
    }
}
