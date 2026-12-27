//! Fresh exact-snapshot analysis views (#684, plan §6.14–6.16; D42, D49).
//!
//! A view is an isolated structural analysis of one retained snapshot, kept
//! as a sealed generation and answered through the AQ0 envelope. It is what
//! X3 (#685) and L3 consume to ask about a candidate without touching
//! canonical graph state.
//!
//! The X2 experiment also built incremental overlays: a candidate reusing an
//! analysed base's per-file extractions. They were exactly as correct as a
//! fresh analysis but gave no measurable gain, because walking, reading,
//! decoding and linking cost as much as the parsing saved. The user decided
//! to drop them (decision record: `local-v3-x2-private-views.md`). Overlays
//! and stacking are refused explicitly, and the indexer is unchanged.
//!
//! ```text
//! <collaboration project dir>/views/<view>/
//!   .build.lock          exclusive while a generation is being built
//!   CURRENT              "gen-<n>": the published generation
//!   RETIRED              present once the view is retired
//!   holds/<id>.json      consumers that rely on the view (X3 reports, L3)
//!   gen-<n>/             sealed: never modified after publication
//!     manifest.json      identity, profile, coverage, fact digest, costs
//!     facts/.aethyme/graph/   linked fragments for this snapshot
//!     .pin               readers hold it shared
//!   building-<n>-<pid>/  in progress; never read
//! ```
//!
//! - **Isolation.** Nothing here writes a repository, its canonical
//!   `.aethyme/graph` fragments or producer `_overlays`, or calls the graph
//!   refresh, so the active-session refresh guard is never reached. The
//!   retained snapshot is materialised inside the view's build directory.
//! - **Generations.** Built privately, sealed with a manifest, published by
//!   one rename, and only then named by `CURRENT`. A crash before either step
//!   publishes nothing.
//! - **Readers** pin a generation with a shared lock on its `.pin`, taken
//!   under the archive's store-wide shared lock like every other pin, so a
//!   reclamation apply never races a new reader.
//! - **Reclamation** belongs to `collaboration_gc` (the `view` class): it
//!   removes retired and superseded generations and stale build directories,
//!   never `CURRENT`, a pinned generation or a held view.

use crate::collaboration_state::CollaborationStore;
use aethyme_contracts::experimental_v0::analysis::ANALYSIS_PROFILE_SCHEMA;
use aethyme_contracts::experimental_v0::analysis::{
    AnalysisEnvelope, Coverage, Freshness, Limits, Operation, Outcome, ProfileRef, Subject,
    profile_id,
};
use aethyme_contracts::experimental_v0::canonical_json::{Object, Value};
use aethyme_contracts::experimental_v0::{Record, SourceSnapshotId};
use aethyme_graph_indexer::{
    IndexerContext, WalkOptions, default_registry, index_repo_to_disk_with, link_repo,
};
use aethyme_graph_schema::{EdgeKind, NodeId, NodeKind};
use aethyme_graph_storage::FragmentStore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

macro_rules! fault {
    ($options:expr, $at:ident) => {
        #[cfg(test)]
        $options.check(Fault::$at)?;
    };
}

mod answers;
mod errors;
mod facts;
mod files;
mod generate;
mod generations;
mod hold_files;
mod hold_names;
mod holds;
mod impact;
mod locks;
mod names;
mod opening;
mod overlay;
mod profile;
mod references;
mod release;
mod retire;
mod retirement;
mod values;

use errors::io;
use files::files_under;
use files::sync_dir;
use files::write_synced;
pub use generate::build_view;
#[cfg(test)]
use generate::build_view_with_limits;
pub(crate) use generations::current_generation;
use generations::generations;
use generations::read_manifest;
use generations::try_exclusive;
#[cfg(test)]
use hold_files::create_hold_temporary;
use hold_files::ensure_holds_dir;
use hold_files::write_hold_atomic;
use hold_names::hold_filename;
use hold_names::holds_dir;
use hold_names::is_hold_temporary;
use holds::ensure_existing_hold_belongs_to;
pub use holds::hold_view;
#[cfg(test)]
use locks::lifecycle_lock_path;
use locks::lock_lifecycle;
use locks::lock_lifecycle_shared;
use locks::open_lock;
use names::hex;
pub use names::view_name;
pub(crate) use names::views_root;
pub use opening::open_view;
pub use opening::open_view_for;
pub use overlay::build_overlay;
pub use overlay::view_for_snapshot;
pub(crate) use release::live_holds;
pub use release::release_view_hold;
#[cfg(test)]
use retire::now_ms;
pub use retire::retire;
use retirement::archive_use;
use retirement::is_retired;
use retirement::publish_current;
use values::int;
use values::object;
use values::text;

#[cfg(test)]
#[derive(Debug)]
enum LifecycleLockEvent {
    Blocked(PathBuf),
    Finished(&'static str),
}

#[cfg(test)]
std::thread_local! {
    static LIFECYCLE_LOCK_EVENTS: std::cell::RefCell<
        Option<std::sync::mpsc::Sender<LifecycleLockEvent>>
    > = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn send_lifecycle_lock_event(event: LifecycleLockEvent) {
    LIFECYCLE_LOCK_EVENTS.with(|events| {
        if let Some(sender) = events.borrow().as_ref() {
            let _ = sender.send(event);
        }
    });
}

/// The manifest schema of a view generation.
pub const VIEW_SCHEMA: &str = "aethyme.analysis-view/experimental-v0";

const PRODUCER: &str = "aethyme-structural-indexer";

const VIEWS_DIR: &str = "views";

/// Languages whose parser is part of the profile.
const PROFILE_LANGUAGES: &[&str] = &["javascript", "php", "python", "rust", "typescript"];

/// Edge kinds the queries traverse.
const QUERY_EDGES: &[EdgeKind] = &[EdgeKind::Calls, EdgeKind::Imports, EdgeKind::References];

/// What produced a view's facts. A view answers only under the profile it
/// was built with; another profile gets its own view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewProfile {
    pub producer: String,
    pub producer_version: String,
    pub repo_name: String,
    /// Language → parser, as the indexer registry reports it.
    pub parsers: BTreeMap<String, String>,
}

/// A view's published state (§6.16). Building and failed generations are
/// never published, so a reader only ever sees these two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewState {
    Ready,
    /// Published, but some files were not fully analysed.
    Partial,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewCosts {
    pub build_us: u128,
    /// Materialising the retained snapshot.
    pub materialize_us: u128,
    /// Walking, reading and extracting.
    pub index_us: u128,
    /// Linking.
    pub link_us: u128,
    pub fact_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewManifest {
    pub schema: String,
    pub view: String,
    pub generation: u64,
    pub snapshot: String,
    pub profile: ViewProfile,
    pub profile_digest: String,
    pub state: ViewState,
    pub coverage_mode: String,
    pub safe_to_use: bool,
    pub coverage_gaps: Vec<String>,
    /// SHA-256 over every linked fragment, in path order.
    pub fragment_set_sha256: String,
    pub costs: ViewCosts,
}

#[derive(Debug, thiserror::Error)]
pub enum ViewError {
    #[error("view {view} does not exist or has no published generation")]
    NotFound { view: String },
    #[error("view {view} is retired")]
    Retired { view: String },
    #[error(
        "incremental overlays and stacked views are not supported: the X2 experiment measured \
         no gain over a fresh analysis, so analyse the candidate snapshot directly"
    )]
    OverlaysUnsupported,
    #[error("view {view} was built under profile {found}, not {expected}")]
    IncompatibleProfile {
        view: String,
        expected: String,
        found: String,
    },
    #[error("view {view} is held by {holders} consumer(s); release the holds first")]
    Held { view: String, holders: usize },
    #[error("view {view} generation {generation} is pinned by a reader")]
    Pinned { view: String, generation: u64 },
    #[error("holder must be 1-200 bytes")]
    InvalidHolder,
    #[error("snapshot {snapshot} could not be materialised: {source}")]
    Source {
        snapshot: String,
        source: crate::collaboration_archive::ArchiveError,
    },
    #[error(transparent)]
    Sensitive(#[from] crate::collaboration_sensitive::SensitiveError),
    #[error("indexing failed: {0}")]
    Index(String),
    #[error("corrupt view {view}: {detail}")]
    Corrupt { view: String, detail: String },
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[cfg(test)]
    #[error("injected crash at {0:?}")]
    Injected(Fault),
}

/// Points at which a test can stop a build, as a crash would.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    AfterIndex,
    AfterLink,
    BeforePublish,
    BeforeCurrent,
}

/// How to build a view.
#[derive(Debug, Clone)]
pub struct ViewOptions {
    pub profile: ViewProfile,
    #[cfg(test)]
    pub fault: Option<Fault>,
}

// ----------------------------------------------------------------- locks

// ------------------------------------------------------------ generations

// ------------------------------------------------------------------ build

/// A published, pinned generation.
#[derive(Debug)]
pub struct ViewReader {
    dir: PathBuf,
    project_dir: PathBuf,
    manifest: ViewManifest,
    _pin: File,
}

// ---------------------------------------------------------------- readers

/// What a query found, before it is wrapped in the AQ0 envelope.
struct Answer {
    complete: bool,
    truncated: bool,
    gaps: Vec<String>,
    result: Value,
}

struct Facts {
    file_of: BTreeMap<NodeId, String>,
    name_of: BTreeMap<NodeId, (NodeKind, Option<String>)>,
    /// target → (source, kind)
    incoming: BTreeMap<NodeId, Vec<(NodeId, EdgeKind)>>,
    by_file: BTreeMap<String, Vec<NodeId>>,
}

// -------------------------------------------------------------- lifecycle

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct ViewHold {
    pub holder: String,
    pub until_ms: Option<i64>,
}

#[derive(Debug, Default)]
pub(crate) struct LiveHolds {
    pub count: usize,
    pub unknown: Vec<String>,
}

static HOLD_TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

struct HoldTemporary(PathBuf);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collaboration_archive::{pin_commit, retain_snapshot};
    use crate::collaboration_state::{CollaborationRoot, ProjectKey};
    use std::sync::{Arc, Barrier, mpsc};
    use std::thread;
    use std::time::Duration;

    fn track_lifecycle_lock_events(sender: mpsc::Sender<LifecycleLockEvent>) {
        LIFECYCLE_LOCK_EVENTS.with(|events| *events.borrow_mut() = Some(sender));
    }

    fn git(repo: &Path, args: &[&str]) {
        let output = std::process::Command::new("/usr/bin/env")
            .arg("git")
            .args(args)
            .current_dir(repo)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn write(repo: &Path, path: &str, text: &str) {
        let path = repo.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    const A: &str = "def f():\n    return 1\n\n\ndef unused():\n    return 2\n";
    const B: &str = "from lib.a import f\n\n\ndef main():\n    return f()\n";
    const C: &str = "from app.b import main\n\n\ndef run():\n    return main() + h()\n";

    /// lib/a.py defines f; app/b.py calls it; app/c.py calls b.main and an
    /// absent h; the README links to lib/a.py.
    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        git(repo, &["init", "-q", "-b", "main"]);
        write(repo, "lib/a.py", A);
        write(repo, "app/b.py", B);
        write(repo, "app/c.py", C);
        write(repo, "README.md", "See [a](lib/a.py).\n");
        git(repo, &["add", "-A"]);
        git(repo, &["commit", "-qm", "base"]);
        dir
    }

    fn store(host: &Path) -> CollaborationStore {
        CollaborationStore::open(
            &CollaborationRoot::under_host_state(host),
            &ProjectKey::parse("proj-x2").unwrap(),
            &[],
        )
        .unwrap()
    }

    fn retain(store: &mut CollaborationStore, repo: &Path) -> SourceSnapshotId {
        let commit = pin_commit(repo, "HEAD").unwrap();
        retain_snapshot(store, repo, &commit).unwrap().snapshot_id
    }

    fn options() -> ViewOptions {
        ViewOptions::new(ViewProfile::current("fixture"))
    }

    use crate::collaboration_gc::{GcOptions, ItemKind, RetentionClass, apply, plan};

    const SYMBOLS: &[&str] = &["f", "g", "h", "main", "run", "unused"];
    const CHANGED: &[&[&str]] = &[&["lib/a.py"], &["app/b.py"], &["lib/a2.py"], &["app/d.py"]];

    /// Every answer a view gives on the fixture queries, with provenance
    /// (generation, view name, mode) removed: AQ2 compares the rest exactly.
    fn answers(reader: &ViewReader) -> Vec<String> {
        let mut out = Vec::new();
        let mut push = |mut envelope: AnalysisEnvelope| {
            envelope.provenance = None;
            out.push(String::from_utf8(envelope.to_record().0).unwrap());
        };
        for symbol in SYMBOLS {
            push(reader.find_references(symbol, 64).unwrap());
        }
        for paths in CHANGED {
            push(reader.explain_impact(paths, 64).unwrap());
        }
        out
    }

    fn references(
        reader: &ViewReader,
        symbol: &str,
    ) -> (Vec<(String, String, String)>, Vec<String>) {
        let envelope = reader.find_references(symbol, 64).unwrap();
        let Some(Value::Object(result)) = &envelope.result else {
            panic!("no result")
        };
        let Some(Value::Array(items)) = result.get("references") else {
            panic!("no references")
        };
        let field = |item: &Value, key: &str| match item {
            Value::Object(item) => match item.get(key) {
                Some(Value::String(value)) => value.clone(),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        };
        (
            items
                .iter()
                .map(|item| (field(item, "from"), field(item, "kind"), field(item, "to")))
                .collect(),
            envelope.gaps,
        )
    }

    fn impacted(reader: &ViewReader, paths: &[&str]) -> Vec<String> {
        let envelope = reader.explain_impact(paths, 64).unwrap();
        let Some(Value::Object(result)) = &envelope.result else {
            panic!("no result")
        };
        match result.get("impacted") {
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| match item {
                    Value::String(path) => path.clone(),
                    other => panic!("{other:?}"),
                })
                .collect(),
            other => panic!("{other:?}"),
        }
    }

    /// Make every entry under `views/` three days old, as if the grace
    /// period had passed. Nothing is followed through a link.
    fn age_views(store: &CollaborationStore) {
        let then = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 86_400);
        let mut pending = vec![views_root(store)];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                if metadata.is_dir() {
                    pending.push(path.clone());
                }
                if metadata.is_dir() || metadata.is_file() {
                    File::open(&path).unwrap().set_modified(then).unwrap();
                }
            }
        }
    }

    fn view_items(store: &mut CollaborationStore) -> Vec<(ItemKind, String)> {
        plan(store, &GcOptions::default())
            .unwrap()
            .reclaimable
            .into_iter()
            .filter(|item| item.class == RetentionClass::View)
            .map(|item| (item.kind, item.relpath))
            .collect()
    }

    fn reclaim_views(store: &mut CollaborationStore) -> Vec<String> {
        let plan = plan(store, &GcOptions::default()).unwrap();
        if plan.reclaimable.is_empty() {
            return Vec::new();
        }
        apply(store, &plan.digest, &GcOptions::default())
            .unwrap()
            .reclaimed
            .into_iter()
            .filter(|item| item.class == RetentionClass::View)
            .map(|item| item.relpath)
            .collect()
    }

    /// Independently annotated interactions on the fixture: written from
    /// the source, not from the indexer's output.
    #[test]
    fn known_interactions_hold() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut store = store(host.path());
        let snapshot = retain(&mut store, repo.path());
        let view = build_view(&store, &snapshot, &options()).unwrap();
        let reader = open_view(&store, &view).unwrap();
        let (refs, _) = references(&reader, "f");
        assert!(
            refs.iter()
                .any(|(from, kind, to)| from == "app/b.py" && kind == "calls" && to == "lib/a.py"),
            "{refs:?}"
        );
        let (refs, _) = references(&reader, "main");
        assert!(
            refs.iter()
                .any(|(from, kind, to)| from == "app/c.py" && kind == "calls" && to == "app/b.py"),
            "{refs:?}"
        );
        // c.py's call to the absent h is not invented.
        let (refs, _) = references(&reader, "h");
        assert!(refs.is_empty(), "{refs:?}");
        let impact = impacted(&reader, &["lib/a.py"]);
        assert!(impact.contains(&"app/b.py".to_string()), "{impact:?}");
        assert!(impact.contains(&"app/c.py".to_string()), "{impact:?}");
    }

    /// A deleted target leaves no ghost: the reference becomes an explicit
    /// unresolved gap and coverage is partial, never complete-and-empty.
    #[test]
    fn a_deleted_target_is_an_unresolved_gap_not_absence() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut store = store(host.path());
        std::fs::remove_file(repo.path().join("lib/a.py")).unwrap();
        git(repo.path(), &["add", "-A"]);
        git(repo.path(), &["commit", "-qm", "deleted"]);
        let snapshot = retain(&mut store, repo.path());
        let reader = view_for_snapshot(&store, &snapshot, &options()).unwrap();
        let envelope = reader.find_references("f", 64).unwrap();
        assert!(!envelope.absence_is_evidence());
        let (refs, gaps) = references(&reader, "f");
        assert!(refs.iter().all(|(_, _, to)| to != "lib/a.py"), "{refs:?}");
        assert!(
            gaps.iter()
                .any(|gap| gap.starts_with("unresolved_references")),
            "{gaps:?}"
        );
    }

    /// X2's overlays were measured and dropped; stacking with them.
    #[test]
    fn overlays_and_stacking_are_refused() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut store = store(host.path());
        let snapshot = retain(&mut store, repo.path());
        let view = build_view(&store, &snapshot, &options()).unwrap();
        let error = build_overlay(&store, &view, &snapshot, &options()).unwrap_err();
        assert_eq!(error.code(), "overlays_unsupported", "{error}");
    }

    #[test]
    fn bounded_snapshot_refusal_preserves_building_debris_without_materializing_source() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut store = store(host.path());
        let snapshot = retain(&mut store, repo.path());
        let mut tiny = crate::execution_snapshot::RECONSTRUCTION_LIMITS;
        tiny.max_output_bytes = 0;

        let error = build_view_with_limits(&store, &snapshot, &options(), tiny).unwrap_err();
        assert!(matches!(
            error,
            ViewError::Source {
                source: crate::collaboration_archive::ArchiveError::ReconstructionLimit {
                    resource: "output_bytes",
                    ..
                },
                ..
            }
        ));

        let view_dir = views_root(&store).join(view_name(&snapshot, &options().profile));
        let building = std::fs::read_dir(&view_dir)
            .unwrap()
            .map(Result::unwrap)
            .find(|entry| entry.file_name().to_string_lossy().starts_with("building-"))
            .expect("failed build debris remains available to the existing GC lifecycle");
        assert!(building.path().is_dir());
        assert!(!building.path().join("source").exists());

        let view = build_view(&store, &snapshot, &options()).unwrap();
        let reader = open_view(&store, &view).unwrap();
        assert_eq!(reader.manifest().snapshot, snapshot.to_string());
        assert_eq!(reader.manifest().generation, 1);
        assert!(!building.path().exists());
    }

    /// T90: a view answers only under the profile it was built with; another
    /// producer version gets a separate view, never the old facts.
    #[test]
    fn a_view_answers_only_under_its_profile() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut store = store(host.path());
        let snapshot = retain(&mut store, repo.path());
        let old = ViewOptions::new(ViewProfile::with_version("fixture", "0.0.0-old"));
        let old_view = build_view(&store, &snapshot, &old).unwrap();
        let error = open_view_for(&store, &old_view, &options().profile).unwrap_err();
        assert_eq!(error.code(), "incompatible_analysis_profile", "{error}");
        let current = view_for_snapshot(&store, &snapshot, &options()).unwrap();
        assert_ne!(current.manifest().view, old_view);
        assert_eq!(current.manifest().profile, options().profile);
        assert_ne!(old.profile.reference(), options().profile.reference());
    }

    /// T76: a build stopped at any point publishes nothing, and readers keep
    /// the previous generation; reclamation removes the debris after grace.
    #[test]
    fn a_crash_never_publishes_a_partial_generation() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut store = store(host.path());
        let snapshot = retain(&mut store, repo.path());
        let view = build_view(&store, &snapshot, &options()).unwrap();
        let before = answers(&open_view(&store, &view).unwrap());
        for fault in [
            Fault::AfterIndex,
            Fault::AfterLink,
            Fault::BeforePublish,
            Fault::BeforeCurrent,
        ] {
            let mut crashing = options();
            crashing.fault = Some(fault);
            let error = build_view(&store, &snapshot, &crashing).unwrap_err();
            assert_eq!(error.code(), "injected", "{fault:?}");
            let reader = open_view(&store, &view).unwrap();
            assert_eq!(reader.manifest().generation, 1, "{fault:?}");
            assert_eq!(answers(&reader), before, "{fault:?}");
        }
        // Debris inside the grace period is kept.
        assert!(view_items(&mut store).is_empty());
        age_views(&store);
        let reclaimed = after_release(|| {
            let reclaimed = reclaim_views(&mut store);
            (!reclaimed.is_empty()).then_some(reclaimed)
        });
        // Each retry reuses `building-2-<pid>`; the last crash published
        // gen-2 without naming it, so that is the only debris left.
        assert_eq!(reclaimed, [format!("views/{view}/gen-2")]);
        assert_eq!(generations(&views_root(&store).join(&view)).unwrap(), [1]);
        assert_eq!(answers(&open_view(&store, &view).unwrap()), before);
    }

    /// T76: a reader keeps the generation it pinned while a newer one
    /// publishes; reclamation takes it only once the reader is gone, and
    /// never takes `CURRENT`.
    #[test]
    fn a_pinned_generation_and_current_are_never_reclaimed() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut store = store(host.path());
        let snapshot = retain(&mut store, repo.path());
        let view = build_view(&store, &snapshot, &options()).unwrap();
        let reader = open_view(&store, &view).unwrap();
        let before = answers(&reader);
        build_view(&store, &snapshot, &options()).unwrap();
        age_views(&store);
        let items = after_release(|| {
            let plan = plan(&mut store, &GcOptions::default()).unwrap();
            (plan
                .retained
                .get(&RetentionClass::View)
                .is_some_and(|total| total.objects == 1))
            .then_some(view_items(&mut store))
        });
        assert!(items.is_empty(), "pinned or current reclaimable: {items:?}");
        assert_eq!(answers(&reader), before);
        drop(reader);
        let reclaimed = after_release(|| {
            let reclaimed = reclaim_views(&mut store);
            (!reclaimed.is_empty()).then_some(reclaimed)
        });
        assert_eq!(reclaimed, [format!("views/{view}/gen-1")]);
        assert_eq!(open_view(&store, &view).unwrap().manifest().generation, 2);
    }

    /// An abandoned build directory is reclaimed once it is older than grace
    /// and nobody holds the build lock.
    #[test]
    fn stale_build_debris_is_reclaimed_after_grace() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut store = store(host.path());
        let snapshot = retain(&mut store, repo.path());
        let view = build_view(&store, &snapshot, &options()).unwrap();
        let mut crashing = options();
        crashing.fault = Some(Fault::AfterLink);
        build_view(&store, &snapshot, &crashing).unwrap_err();
        assert!(view_items(&mut store).is_empty());
        age_views(&store);
        let items = after_release(|| {
            let items = view_items(&mut store);
            (!items.is_empty()).then_some(items)
        });
        assert_eq!(
            items,
            [(
                ItemKind::ViewBuild,
                format!("views/{view}/building-2-{}", std::process::id())
            )]
        );
    }

    /// A superseded generation stays for the grace period after `CURRENT`
    /// moved on.
    #[test]
    fn a_superseded_generation_waits_for_grace() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut store = store(host.path());
        let snapshot = retain(&mut store, repo.path());
        let view = build_view(&store, &snapshot, &options()).unwrap();
        build_view(&store, &snapshot, &options()).unwrap();
        assert!(view_items(&mut store).is_empty());
        age_views(&store);
        let items = after_release(|| {
            let items = view_items(&mut store);
            (!items.is_empty()).then_some(items)
        });
        assert_eq!(
            items,
            [(ItemKind::ViewGeneration, format!("views/{view}/gen-1"))]
        );
    }

    /// Nothing in a view is reclaimed while it is being built, or while a
    /// consumer holds it.
    #[test]
    fn a_held_or_building_view_keeps_everything() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut store = store(host.path());
        let snapshot = retain(&mut store, repo.path());
        let view = build_view(&store, &snapshot, &options()).unwrap();
        build_view(&store, &snapshot, &options()).unwrap();
        hold_view(&store, &view, "x3-report-1", None).unwrap();
        age_views(&store);
        assert!(view_items(&mut store).is_empty(), "held");
        assert!(release_view_hold(&mut store, &view, "x3-report-1").unwrap());
        // An expired hold no longer protects.
        hold_view(&store, &view, "x3-report-2", Some(1)).unwrap();
        age_views(&store);
        let building = open_lock(&views_root(&store).join(&view).join(".build.lock")).unwrap();
        building.lock().unwrap();
        assert!(view_items(&mut store).is_empty(), "building");
        drop(building);
        let items = after_release(|| {
            let items = view_items(&mut store);
            (!items.is_empty()).then_some(items)
        });
        assert_eq!(items.len(), 1, "{items:?}");
    }

    #[test]
    fn a_quarantined_project_allows_only_metadata_hold_release() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut store = store(host.path());
        let snapshot = retain(&mut store, repo.path());
        let view = build_view(&store, &snapshot, &options()).unwrap();
        hold_view(&store, &view, "operator", None).unwrap();

        let owner =
            crate::local_target::acquire_controller(&mut store, "target", "appointed").unwrap();
        let frozen = crate::local_authority::freeze(
            &mut store,
            owner.authority_epoch(),
            "sensitive response",
        )
        .unwrap();
        let incident = format!("sha256:{}", "b".repeat(64));
        crate::collaboration_sensitive::quarantine(
            &mut store,
            &incident,
            "local-operator",
            frozen.epoch.as_str(),
            crate::collaboration_sensitive::ReasonCode::SuspectedTestSecretExposure,
        )
        .unwrap();

        assert!(open_view(&store, &view).is_err());
        assert!(release_view_hold(&mut store, &view, "operator").unwrap());
        assert!(open_view(&store, &view).is_err());
    }

    #[test]
    fn hold_publications_allocate_distinct_exclusive_temporaries() {
        let dir = tempfile::tempdir().unwrap();
        let (first_path, first) = create_hold_temporary(dir.path()).unwrap();
        let (second_path, second) = create_hold_temporary(dir.path()).unwrap();
        assert_ne!(first_path, second_path);
        assert!(first_path.is_file());
        assert!(second_path.is_file());
        drop((first, second));
    }

    #[test]
    fn hold_publication_preserves_another_temporary_file() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut store = store(host.path());
        let snapshot = retain(&mut store, repo.path());
        let view = build_view(&store, &snapshot, &options()).unwrap();
        let holds = holds_dir(&views_root(&store).join(&view));
        std::fs::create_dir(&holds).unwrap();
        let other_temporary = holds.join(".hold.tmp");
        std::fs::write(&other_temporary, b"another publisher's temporary bytes").unwrap();

        hold_view(&store, &view, "new-holder", None).unwrap();

        assert_eq!(
            std::fs::read(&other_temporary).unwrap(),
            b"another publisher's temporary bytes"
        );
        let published: ViewHold = serde_json::from_slice(
            &std::fs::read(holds.join(hold_filename("new-holder"))).unwrap(),
        )
        .unwrap();
        assert_eq!(published.holder, "new-holder");
        assert_eq!(published.until_ms, None);
    }

    #[test]
    fn concurrent_holds_preserve_each_holder_and_expiry() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut setup = store(host.path());
        let snapshot = retain(&mut setup, repo.path());
        let view = build_view(&setup, &snapshot, &options()).unwrap();
        let barrier = Arc::new(Barrier::new(3));
        let (done_tx, done_rx) = mpsc::channel();
        let expiry = now_ms() + 60_000;

        for (holder, until_ms) in [("holder-a", None), ("holder-b", Some(expiry))] {
            let barrier = Arc::clone(&barrier);
            let tx = done_tx.clone();
            let store = store(host.path());
            let view = view.clone();
            thread::spawn(move || {
                barrier.wait();
                tx.send(hold_view(&store, &view, holder, until_ms).map_err(|error| error.code()))
                    .unwrap();
            });
        }
        drop(done_tx);
        barrier.wait();
        for _ in 0..2 {
            done_rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
        }

        let dir = holds_dir(&views_root(&setup).join(&view));
        let first: ViewHold =
            serde_json::from_slice(&std::fs::read(dir.join(hold_filename("holder-a"))).unwrap())
                .unwrap();
        let second: ViewHold =
            serde_json::from_slice(&std::fs::read(dir.join(hold_filename("holder-b"))).unwrap())
                .unwrap();
        assert_eq!(first.holder, "holder-a");
        assert_eq!(first.until_ms, None);
        assert_eq!(second.holder, "holder-b");
        assert_eq!(second.until_ms, Some(expiry));
        let scan = live_holds(&views_root(&setup).join(&view), now_ms()).unwrap();
        assert_eq!(scan.count, 2);
        assert!(scan.unknown.is_empty(), "{:?}", scan.unknown);
    }

    #[test]
    fn unknown_holds_keep_views_during_plan_and_apply() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut store = store(host.path());
        let snapshot = retain(&mut store, repo.path());
        let view = build_view(&store, &snapshot, &options()).unwrap();
        build_view(&store, &snapshot, &options()).unwrap();
        let view_dir = views_root(&store).join(&view);
        let holds = holds_dir(&view_dir);
        std::fs::create_dir(&holds).unwrap();
        let broken = hold_filename("broken-json");
        std::fs::write(holds.join(&broken), b"{").unwrap();
        let mismatched = hold_filename("expected-holder");
        std::fs::write(
            holds.join(&mismatched),
            serde_json::to_vec(&ViewHold {
                holder: "different-holder".into(),
                until_ms: Some(1),
            })
            .unwrap(),
        )
        .unwrap();
        let scan = live_holds(&view_dir, now_ms()).unwrap();
        assert_eq!(scan.count, 2);
        assert!(scan.unknown.contains(&broken));
        assert!(scan.unknown.contains(&mismatched));
        assert_eq!(retire(&store, &view).unwrap_err().code(), "held");

        age_views(&store);
        let protected = plan(&mut store, &GcOptions::default()).unwrap();
        assert!(
            protected
                .unknown
                .contains(&format!("views/{view}/holds/{broken}"))
        );
        assert!(
            protected
                .unknown
                .contains(&format!("views/{view}/holds/{mismatched}"))
        );
        assert!(
            protected
                .reclaimable
                .iter()
                .all(|item| item.relpath != format!("views/{view}/gen-1"))
        );

        std::fs::remove_dir_all(&holds).unwrap();
        let clean_plan = plan(&mut store, &GcOptions::default()).unwrap();
        assert!(
            clean_plan
                .reclaimable
                .iter()
                .any(|item| item.relpath == format!("views/{view}/gen-1"))
        );
        std::fs::write(&holds, b"not a directory").unwrap();
        assert_eq!(retire(&store, &view).unwrap_err().code(), "corrupt_view");
        assert!(!view_dir.join("RETIRED").exists());

        let report = apply(&mut store, &clean_plan.digest, &GcOptions::default()).unwrap();
        assert!(
            report
                .reclaimed
                .iter()
                .all(|item| item.relpath != format!("views/{view}/gen-1"))
        );
        assert!(view_dir.join("gen-1").is_dir());
    }

    #[test]
    fn hold_and_retire_wait_for_the_same_lifecycle_lock() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut setup = store(host.path());
        let snapshot = retain(&mut setup, repo.path());
        let view = build_view(&setup, &snapshot, &options()).unwrap();
        let view_dir = views_root(&setup).join(&view);
        let lifecycle = lock_lifecycle(&view_dir).unwrap();
        let (event_tx, event_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();

        let hold_events = event_tx.clone();
        let hold_done = done_tx.clone();
        let hold_store = store(host.path());
        let hold_view_name = view.clone();
        let hold_thread = thread::spawn(move || {
            track_lifecycle_lock_events(hold_events);
            hold_done
                .send((
                    "hold",
                    hold_view(&hold_store, &hold_view_name, "race-holder", None)
                        .map_err(|error| error.code()),
                ))
                .unwrap();
            send_lifecycle_lock_event(LifecycleLockEvent::Finished("hold"));
        });

        let retire_events = event_tx.clone();
        let retire_done = done_tx;
        let retire_store = store(host.path());
        let retire_view_name = view.clone();
        let retire_thread = thread::spawn(move || {
            track_lifecycle_lock_events(retire_events);
            retire_done
                .send((
                    "retire",
                    retire(&retire_store, &retire_view_name).map_err(|error| error.code()),
                ))
                .unwrap();
            send_lifecycle_lock_event(LifecycleLockEvent::Finished("retire"));
        });

        let expected = lifecycle_lock_path(&view_dir);
        let mut blocked_paths = Vec::new();
        let mut early_finishes = Vec::new();
        while blocked_paths.len() < 2 && early_finishes.is_empty() {
            match event_rx.recv_timeout(Duration::from_secs(5)) {
                Ok(LifecycleLockEvent::Blocked(path)) => blocked_paths.push(path),
                Ok(LifecycleLockEvent::Finished(operation)) => early_finishes.push(operation),
                Err(mpsc::RecvTimeoutError::Timeout | mpsc::RecvTimeoutError::Disconnected) => {
                    break;
                }
            }
        }
        drop(lifecycle);

        let mut outcomes = Vec::new();
        while outcomes.len() < 2 {
            outcomes.push(done_rx.recv_timeout(Duration::from_secs(5)).unwrap());
        }
        hold_thread.join().unwrap();
        retire_thread.join().unwrap();
        assert_eq!(blocked_paths, vec![expected.clone(), expected.clone()]);
        assert!(
            early_finishes.is_empty(),
            "an operation finished before locking"
        );
        let first = outcomes.remove(0);
        let second = outcomes.remove(0);
        let hold_result = if first.0 == "hold" { first.1 } else { second.1 };
        let retire_result = if first.0 == "retire" {
            first.1
        } else {
            second.1
        };
        assert_ne!(hold_result.is_ok(), retire_result.is_ok());
        if hold_result.is_ok() {
            assert!(!view_dir.join("RETIRED").exists());
            assert_eq!(live_holds(&view_dir, now_ms()).unwrap().count, 1);
        } else {
            assert!(view_dir.join("RETIRED").is_file());
        }
    }

    #[test]
    fn opening_a_view_pins_before_retirement_can_finish() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut setup = store(host.path());
        let snapshot = retain(&mut setup, repo.path());
        let view = build_view(&setup, &snapshot, &options()).unwrap();
        let view_dir = views_root(&setup).join(&view);
        let lifecycle = lock_lifecycle(&view_dir).unwrap();
        let reader_store = store(host.path());
        let reader_view_name = view.clone();
        let (event_tx, event_rx) = mpsc::channel();
        let (reader_tx, reader_rx) = mpsc::channel();
        let reader_thread = thread::spawn(move || {
            track_lifecycle_lock_events(event_tx);
            reader_tx
                .send(open_view(&reader_store, &reader_view_name))
                .unwrap();
            send_lifecycle_lock_event(LifecycleLockEvent::Finished("open"));
        });
        let blocked_path = match event_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(LifecycleLockEvent::Blocked(path)) => Some(path),
            Ok(LifecycleLockEvent::Finished(_))
            | Err(mpsc::RecvTimeoutError::Timeout | mpsc::RecvTimeoutError::Disconnected) => None,
        };
        drop(lifecycle);
        let reader_result = reader_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        reader_thread.join().unwrap();
        assert_eq!(blocked_path, Some(lifecycle_lock_path(&view_dir)));
        let reader = reader_result.unwrap();
        assert_eq!(retire(&setup, &view).unwrap_err().code(), "pinned");
        drop(reader);
    }

    #[test]
    fn build_publication_waits_for_retirement_lock() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut setup = store(host.path());
        let snapshot = retain(&mut setup, repo.path());
        let view = build_view(&setup, &snapshot, &options()).unwrap();
        let survey = plan(&mut setup, &GcOptions::default()).unwrap();
        assert!(
            !survey
                .unknown
                .contains(&format!("views/{view}/.lifecycle.lock"))
        );
        retire(&setup, &view).unwrap();
        let view_dir = views_root(&setup).join(&view);
        let second_generation = view_dir.join("gen-2");
        std::fs::create_dir(&second_generation).unwrap();
        std::fs::write(second_generation.join(".pin"), b"").unwrap();
        let lifecycle = lock_lifecycle(&view_dir).unwrap();
        let publish_store = store(host.path());
        let publish_view_dir = view_dir.clone();
        let (event_tx, event_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let publish_thread = thread::spawn(move || {
            track_lifecycle_lock_events(event_tx);
            done_tx
                .send(
                    publish_current(&publish_store, &publish_view_dir, 2)
                        .map_err(|error| error.code()),
                )
                .unwrap();
            send_lifecycle_lock_event(LifecycleLockEvent::Finished("publish"));
        });
        let event = event_rx.recv_timeout(Duration::from_secs(5));
        let blocked_path = match event {
            Ok(LifecycleLockEvent::Blocked(path)) => Some(path),
            Ok(LifecycleLockEvent::Finished(_))
            | Err(mpsc::RecvTimeoutError::Timeout | mpsc::RecvTimeoutError::Disconnected) => None,
        };
        assert_eq!(current_generation(&view_dir).unwrap(), Some(1));
        assert!(view_dir.join("RETIRED").is_file());
        drop(lifecycle);
        done_rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        publish_thread.join().unwrap();
        assert_eq!(blocked_path, Some(lifecycle_lock_path(&view_dir)));
        assert_eq!(current_generation(&view_dir).unwrap(), Some(2));
        assert!(!is_retired(&view_dir).unwrap());
    }

    /// T86: a held or pinned view is not retired; a retired view's
    /// generations go without waiting for grace, and retained source stays.
    #[test]
    fn retiring_waits_for_holds_and_readers() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut store = store(host.path());
        let snapshot = retain(&mut store, repo.path());
        let view = build_view(&store, &snapshot, &options()).unwrap();
        hold_view(&store, &view, "l3-context", None).unwrap();
        assert_eq!(retire(&store, &view).unwrap_err().code(), "held");
        release_view_hold(&mut store, &view, "l3-context").unwrap();
        let reader = open_view(&store, &view).unwrap();
        assert_eq!(retire(&store, &view).unwrap_err().code(), "pinned");
        drop(reader);
        after_release(|| match retire(&store, &view) {
            Ok(()) => Some(()),
            Err(error) if error.code() == "pinned" => None,
            Err(error) => panic!("{error}"),
        });
        assert_eq!(open_view(&store, &view).unwrap_err().code(), "retired");
        let reclaimed = after_release(|| {
            let reclaimed = reclaim_views(&mut store);
            (!reclaimed.is_empty()).then_some(reclaimed)
        });
        assert_eq!(reclaimed, [format!("views/{view}/gen-1")]);
        let dest = tempfile::tempdir().unwrap();
        crate::collaboration_archive::reconstruct(&store, &snapshot, &dest.path().join("t"))
            .unwrap();
    }

    /// A symlink under `views/` is unknown: reported, never followed or
    /// removed.
    #[test]
    fn a_symlinked_view_is_unknown_and_untouched() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut store = store(host.path());
        let snapshot = retain(&mut store, repo.path());
        let view = build_view(&store, &snapshot, &options()).unwrap();
        retire(&store, &view).unwrap();
        // Move the retired view elsewhere and link it back.
        let outside = tempfile::tempdir().unwrap();
        let moved = outside.path().join("view");
        std::fs::rename(views_root(&store).join(&view), &moved).unwrap();
        std::os::unix::fs::symlink(&moved, views_root(&store).join(&view)).unwrap();
        let plan = plan(&mut store, &GcOptions::default()).unwrap();
        assert!(
            plan.unknown.contains(&format!("views/{view}")),
            "{:?}",
            plan.unknown
        );
        assert!(view_items(&mut store).is_empty());
        assert!(moved.join("gen-1/manifest.json").is_file());
    }

    /// An apply interrupted while moving view directories is finished by
    /// resume, and the view stays readable throughout.
    #[test]
    fn an_interrupted_view_reclamation_resumes() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut store = store(host.path());
        let snapshot = retain(&mut store, repo.path());
        let view = build_view(&store, &snapshot, &options()).unwrap();
        build_view(&store, &snapshot, &options()).unwrap();
        build_view(&store, &snapshot, &options()).unwrap();
        age_views(&store);
        let plan = after_release(|| {
            let plan = plan(&mut store, &GcOptions::default()).unwrap();
            (plan.reclaimable.len() == 2).then_some(plan)
        });
        let hooks = crate::collaboration_gc::GcHooks {
            fail_after_moves: Some(1),
            ..Default::default()
        };
        let error = crate::collaboration_gc::apply_with(
            &mut store,
            &plan.digest,
            &GcOptions::default(),
            &hooks,
        )
        .unwrap_err();
        assert!(error.to_string().contains("injected"), "{error}");
        assert_eq!(open_view(&store, &view).unwrap().manifest().generation, 3);
        let resumed = crate::collaboration_gc::resume(&mut store, &GcOptions::default()).unwrap();
        assert_eq!(resumed.len(), 1);
        assert_eq!(generations(&views_root(&store).join(&view)).unwrap(), [3]);
        assert_eq!(open_view(&store, &view).unwrap().manifest().generation, 3);
    }

    /// T75: two candidates' views built at once stay isolated, and no
    /// canonical graph state or repository is written.
    #[test]
    fn views_are_isolated_and_never_write_canonical_state() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut store = store(host.path());
        let mut candidates = Vec::new();
        for (path, body) in [
            ("lib/a.py", "def f():\n    return 7\n"),
            ("app/b.py", "def main():\n    return 8\n"),
        ] {
            git(repo.path(), &["checkout", "-q", "--detach", "main"]);
            write(repo.path(), path, body);
            git(repo.path(), &["commit", "-qam", path]);
            candidates.push(retain(&mut store, repo.path()));
        }
        let built: Vec<String> = std::thread::scope(|scope| {
            let handles: Vec<_> = candidates
                .iter()
                .map(|snapshot| {
                    let host = host.path();
                    scope.spawn(move || build_view(&store_for(host), snapshot, &options()).unwrap())
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap())
                .collect()
        });
        let a = open_view(&store, &built[0]).unwrap();
        let b = open_view(&store, &built[1]).unwrap();
        assert_ne!(
            a.manifest().fragment_set_sha256,
            b.manifest().fragment_set_sha256
        );
        // B's candidate removed the call to f; A's did not.
        assert!(!references(&a, "f").0.is_empty());
        assert!(references(&b, "f").0.is_empty());
        assert!(!repo.path().join(".aethyme").exists());
        let status = std::process::Command::new("/usr/bin/env")
            .args(["git", "status", "--porcelain"])
            .current_dir(repo.path())
            .output()
            .unwrap();
        assert!(
            status.stdout.is_empty(),
            "{}",
            String::from_utf8_lossy(&status.stdout)
        );
    }

    /// A lock released in this process can stay held for an instant when
    /// another thread forks a child (here, tests running `git`): the child
    /// shares the open file until it execs. Refusing is the safe answer, so
    /// a caller that just released retries briefly.
    fn after_release<T>(mut attempt: impl FnMut() -> Option<T>) -> T {
        for _ in 0..100 {
            if let Some(value) = attempt() {
                return value;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("still held after release")
    }

    fn store_for(host: &Path) -> CollaborationStore {
        store(host)
    }

    /// T83 (partial): readers never wait for a build.
    #[test]
    fn a_reader_does_not_wait_for_a_build() {
        let host = tempfile::tempdir().unwrap();
        let repo = fixture();
        let mut store = store(host.path());
        let snapshot = retain(&mut store, repo.path());
        let view = build_view(&store, &snapshot, &options()).unwrap();
        let held = open_lock(&views_root(&store).join(&view).join(".build.lock")).unwrap();
        held.lock().unwrap();
        let started = Instant::now();
        open_view(&store, &view)
            .unwrap()
            .find_references("f", 8)
            .unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }
}
