//! Advisory graph-impact provider boundary.
//!
//! The broker owns the safety contract around semantic gate advice, but not
//! the graph engine or its storage. Providers therefore return degraded
//! outcomes as data instead of errors: a cold, stale, or broken graph must not
//! prevent path-selected gates from being reported or run.

use aethyme_engine::model::edge::EdgeKind;
use aethyme_engine::store::redb::graph_store::{
    GraphStore, GraphStoreError, NeighborDirection, ReadOnlyGraphStore, StoredNodeKind,
};
use aethyme_graph_storage::{GraphCoverage, read_coverage};
#[cfg(test)]
use patch::{LineRange, PatchChange, PatchFile};
pub use patch::{ParsedPatch, looks_like_patch, parse_patch};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;
pub use symbols_report::{GraphImpactChangedSymbol, GraphImpactChangedSymbolsStatus};

mod callers;
mod diff;
mod documents;
mod freshness;
mod impact_sets;
mod imports;
mod lookup;
mod lookup_states;
mod mode;
mod names;
mod neighbors;
mod patch;
mod patch_header;
mod patch_hunk;
mod patch_report;
#[cfg(test)]
mod patch_tests;
mod path_kinds;
mod provider;
mod revision_report;
mod symbols;
mod symbols_report;
mod symbols_status;
#[cfg(test)]
mod symbols_tests;
mod test_paths;

use callers::caller_frontier;
pub use diff::diff_digest;
pub use diff::parse_diff_text;
use documents::document_frontier;
use freshness::is_safe_repo_relative;
use freshness::modified;
use freshness::newest_modified;
use impact_sets::impact_set;
use impact_sets::missing_edge_kinds;
use impact_sets::risk_hints;
use imports::import_frontier;
use neighbors::bounded_neighbors;
use neighbors::callable_callers;
use neighbors::file_importers;
pub use patch_report::revision_bound_impact_report_for_patch;
use path_kinds::digest_json;
use path_kinds::is_config_path;
use path_kinds::is_manifest_path;
use path_kinds::is_test_path;
pub use revision_report::revision_bound_impact_report;
use test_paths::collect_test_paths;

/// Maximum number of provider-ranked impact paths admitted to one report.
pub const GRAPH_IMPACT_RESULT_LIMIT: usize = 64;

/// Maximum incoming relationship hops from a changed graph node.
pub const GRAPH_IMPACT_MAX_DEPTH: usize = 2;

/// Maximum distinct graph nodes admitted to the bounded traversal.
pub const GRAPH_IMPACT_MAX_NODES: usize = 128;

/// Version of the machine-readable, revision-bound impact projection.
pub const GRAPH_IMPACT_CONTRACT_SCHEMA_VERSION: u32 = 1;

/// Default caller budget for the contract projection.
pub const GRAPH_IMPACT_DEFAULT_BUDGET: usize = GRAPH_IMPACT_MAX_NODES;

/// Hard upper bound for a caller-provided impact budget.
pub const GRAPH_IMPACT_MAX_BUDGET: usize = 4096;

#[derive(Debug, thiserror::Error)]
pub enum GraphImpactContractError {
    #[error("graph impact budget must be between 1 and {GRAPH_IMPACT_MAX_BUDGET}")]
    InvalidBudget,
    #[error("graph impact diff contains unsafe repository path {path:?}")]
    UnsafePath { path: String },
    #[error(
        "graph impact diff JSON must be an array of paths or an object with a changed_files/files array"
    )]
    InvalidDiffShape,
    #[error("graph impact diff JSON path entries must be strings")]
    InvalidDiffEntry,
    #[error("graph impact patch has a malformed hunk header at line {line}")]
    InvalidPatch { line: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphImpactContractStatus {
    Complete,
    Partial,
    Unavailable,
    Stale,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphImpactConfidence {
    High,
    Medium,
    Low,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct GraphImpactRepository {
    pub root: String,
    pub revision: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct GraphImpactRequestSummary {
    pub changed_files: usize,
    pub diff_digest: String,
    pub mode: GraphImpactMode,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct GraphImpactCoverage {
    pub mode: String,
    pub languages: Vec<String>,
    pub parsed_files: u64,
    pub excluded_files: u64,
    pub unsupported_files: u64,
    pub missing_edge_kinds: Vec<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct GraphImpactSet {
    pub direct: Vec<String>,
    pub transitive: Vec<String>,
    pub callers: Vec<String>,
    pub importers: Vec<String>,
    pub documents: Vec<String>,
    pub tests: Vec<String>,
    pub configs: Vec<String>,
    pub manifests: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct GraphImpactRiskHints {
    pub security_surface: bool,
    pub runtime_surface: bool,
    pub workspace_surface: bool,
    pub global_config_surface: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct GraphImpactLimits {
    pub budget: usize,
    pub max_nodes: usize,
    pub max_depth: usize,
    pub max_results: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct GraphImpactProvenance {
    pub graph_revision: Option<String>,
    pub engine_version: String,
    pub request_digest: String,
    pub result_digest: String,
}

/// Stable, conservative impact information for an orchestrator. A report with
/// status `complete` is the only result eligible for an adaptive fast path;
/// all other statuses remain advisory and require the consumer to fall back.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct GraphImpactReport {
    pub schema_version: u32,
    pub repository: GraphImpactRepository,
    pub request: GraphImpactRequestSummary,
    pub status: GraphImpactContractStatus,
    pub confidence: GraphImpactConfidence,
    pub coverage: GraphImpactCoverage,
    pub impact: GraphImpactSet,
    pub risk_hints: GraphImpactRiskHints,
    pub limits: GraphImpactLimits,
    pub provenance: GraphImpactProvenance,
    pub explanations: Vec<String>,
    /// Symbols whose base-revision lines the supplied unified patch touches
    /// (additive; empty unless a patch was given and units are fresh).
    /// `base_content_digest` is the digest from the units of `--revision`.
    pub changed_symbols: Vec<GraphImpactChangedSymbol>,
    pub changed_symbols_status: GraphImpactChangedSymbolsStatus,
    /// True when `changed_symbols` was cut at `limits.max_results`.
    pub changed_symbols_truncated: bool,
    pub changed_symbols_explanation: String,
    /// Hunks, in files that have units, whose base lines overlap no unit
    /// (for example a top-level `use` line). They change no unit digest.
    pub unmapped_hunks: usize,
}

/// Relationship used to derive a bounded graph-impact frontier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphImpactMode {
    Calls,
    Imports,
    Documents,
}

/// Inputs available to an advisory graph-impact provider.
#[derive(Debug, Clone, Copy)]
pub struct GraphImpactQuery<'a> {
    pub repo_root: &'a Path,
    pub changed_files: &'a [String],
    pub mode: GraphImpactMode,
    pub max_results: usize,
    pub max_depth: usize,
    pub max_nodes: usize,
}

/// One provider-proven path from a changed file to an external caller file.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct GraphImpactChain {
    pub changed_file: String,
    pub caller_file: String,
    pub depth: usize,
}

/// Availability/result state returned by a graph-impact provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphImpactStatus {
    Ready,
    GraphMissing,
    GraphStale,
    ProviderError,
}

/// Provider output before the broker derives advisory gate suggestions.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct GraphImpactLookup {
    /// Relationship that actually served this lookup, including degraded
    /// outcomes so callers can explain which mode was requested.
    pub mode: GraphImpactMode,
    pub status: GraphImpactStatus,
    pub impacted_paths: Vec<String>,
    /// Paths reached through explicit incoming Tests edges. This field is
    /// internal to report projection and is omitted from the provider's
    /// serialized compatibility view.
    #[serde(skip_serializing)]
    pub test_paths: Vec<String>,
    pub chains: Vec<GraphImpactChain>,
    pub visited_nodes: usize,
    pub truncated: bool,
    pub explanation: String,
}

/// Read-only source of semantic impact paths. Implementations must not mutate
/// graph or broker state and must translate expected graph failures into a
/// [`GraphImpactLookup`] outcome.
pub trait GraphImpactProvider: Send + Sync {
    fn name(&self) -> &str;
    fn lookup(&self, query: &GraphImpactQuery<'_>) -> GraphImpactLookup;
}

/// Read-only redb provider for bounded incoming graph frontiers.
#[derive(Debug, Default)]
pub struct GraphStoreImpactProvider;

#[derive(Debug)]
struct FrontierNode {
    changed_file: String,
    node_id: String,
    depth: usize,
}

#[derive(Default)]
struct ImportFrontierState {
    queue: VecDeque<FrontierNode>,
    visited: BTreeSet<String>,
    expanded_files: BTreeSet<String>,
    test_targets: BTreeSet<String>,
    truncated: bool,
}

struct TestPathTraversal<'a> {
    visited_nodes: &'a mut BTreeSet<String>,
    remaining_raw_rows: &'a mut usize,
    max_nodes: usize,
    max_results: usize,
    test_paths: &'a mut BTreeSet<String>,
    truncated: &'a mut bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(root: &Path) -> GraphImpactQuery<'_> {
        GraphImpactQuery {
            repo_root: root,
            changed_files: &[],
            mode: GraphImpactMode::Calls,
            max_results: GRAPH_IMPACT_RESULT_LIMIT,
            max_depth: GRAPH_IMPACT_MAX_DEPTH,
            max_nodes: GRAPH_IMPACT_MAX_NODES,
        }
    }

    #[test]
    fn bounded_results_preserve_first_seen_order_and_mark_omissions() {
        let lookup = GraphImpactLookup::ready(
            vec![
                "src/first.rs".into(),
                "../outside.rs".into(),
                "src/first.rs".into(),
                "src/second.rs".into(),
                "src/third.rs".into(),
            ],
            false,
            "fixture",
        )
        .bounded(2);

        assert_eq!(
            lookup.impacted_paths,
            vec!["src/first.rs".to_string(), "src/second.rs".to_string()]
        );
        assert!(lookup.truncated);
    }

    #[test]
    fn degraded_results_never_carry_provider_paths() {
        let mut lookup = GraphImpactLookup::graph_stale("stale fixture");
        lookup.impacted_paths.push("src/unsafe.rs".into());
        lookup.test_paths.push("qa/checks.py".into());
        lookup.truncated = true;

        let bounded = lookup.bounded(GRAPH_IMPACT_RESULT_LIMIT);
        assert!(bounded.impacted_paths.is_empty());
        assert!(bounded.test_paths.is_empty());
        assert!(!bounded.truncated);
    }

    #[test]
    fn bounded_results_share_the_limit_with_explicit_test_paths() {
        let mut lookup = GraphImpactLookup::ready(vec!["src/caller.rs".into()], false, "fixture");
        lookup.test_paths = vec![
            "qa/contract_checks.py".into(),
            "qa/other_checks.py".into(),
            "../outside.py".into(),
        ];

        let bounded = lookup.bounded(2);
        assert_eq!(bounded.impacted_paths, vec!["src/caller.rs"]);
        assert_eq!(bounded.test_paths, vec!["qa/contract_checks.py"]);
        assert!(bounded.truncated);
    }

    #[test]
    fn default_provider_reports_a_cold_graph() {
        let missing = tempfile::tempdir().unwrap();
        let provider = GraphStoreImpactProvider;
        assert_eq!(
            provider.lookup(&query(missing.path())).status,
            GraphImpactStatus::GraphMissing
        );
    }

    #[test]
    fn default_provider_reports_an_empty_warm_graph() {
        let root = tempfile::tempdir().unwrap();
        drop(GraphStore::open(root.path()).unwrap());
        let changed_files = vec!["src/empty.rs".to_string()];
        let lookup = GraphStoreImpactProvider.lookup(&GraphImpactQuery {
            changed_files: &changed_files,
            ..query(root.path())
        });

        assert_eq!(lookup.status, GraphImpactStatus::Ready);
        assert!(lookup.impacted_paths.is_empty());
        assert!(lookup.chains.is_empty());
        assert_eq!(lookup.visited_nodes, 0);
        assert!(!lookup.truncated);
    }

    #[test]
    fn default_provider_reports_a_stale_graph() {
        let stale = tempfile::tempdir().unwrap();
        let stale_aethyme = stale.path().join(".aethyme");
        std::fs::create_dir_all(stale_aethyme.join("graph")).unwrap();
        drop(GraphStore::open(stale.path()).unwrap());
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(stale_aethyme.join("graph/newer.bin"), "fixture").unwrap();
        assert_eq!(
            GraphStoreImpactProvider.lookup(&query(stale.path())).status,
            GraphImpactStatus::GraphStale
        );
    }

    #[test]
    fn default_provider_reports_a_corrupted_graph_without_failing_the_broker() {
        let corrupted = tempfile::tempdir().unwrap();
        let aethyme = corrupted.path().join(".aethyme");
        std::fs::create_dir_all(&aethyme).unwrap();
        std::fs::write(aethyme.join("graph_store.redb"), b"not a redb database").unwrap();

        let lookup = GraphStoreImpactProvider.lookup(&query(corrupted.path()));
        assert_eq!(lookup.status, GraphImpactStatus::ProviderError);
        assert!(lookup.impacted_paths.is_empty());
        assert!(lookup.chains.is_empty());
        assert!(
            lookup
                .explanation
                .contains("could not open graph_store.redb")
        );
    }

    #[test]
    fn warm_graph_walks_a_deterministic_bounded_incoming_calls_frontier() {
        use aethyme_engine::model::edge::Edge;
        use aethyme_engine::model::file::{FileNode, FileRole};
        use aethyme_engine::model::function::FunctionNode;
        use aethyme_engine::model::intern::InternedStr;
        use aethyme_engine::store::redb::graph_store::{insert_edge, insert_file, insert_function};

        fn file(path: &str) -> FileNode {
            FileNode::new(
                "Repo",
                path,
                Some("rust".into()),
                FileRole::Source,
                10,
                100,
                false,
                None,
            )
        }

        fn function(file: &FileNode, name: &str) -> FunctionNode {
            FunctionNode::new(
                "Repo",
                InternedStr::from(file.id.clone()),
                InternedStr::from(file.path.clone()),
                None,
                None,
                InternedStr::from("rust"),
                InternedStr::from(name),
                1,
                InternedStr::from(format!("fn {name}()")),
            )
        }

        let root = tempfile::tempdir().unwrap();
        let store = GraphStore::open(root.path()).unwrap();
        let changed_file = file("src/core.rs");
        let adapter_file = file("src/adapter.rs");
        let caller_file = file("src/service.rs");
        let outer_file = file("src/api.rs");
        let beyond_file = file("src/bin.rs");
        let changed = function(&changed_file, "changed");
        let adapter = function(&adapter_file, "adapter");
        let caller = function(&caller_file, "caller");
        let outer = function(&outer_file, "outer");
        let beyond = function(&beyond_file, "beyond");
        let mut session = store.begin_index().unwrap();
        for file in [
            &changed_file,
            &adapter_file,
            &caller_file,
            &outer_file,
            &beyond_file,
        ] {
            insert_file(&mut session, file).unwrap();
        }
        for function in [&changed, &caller, &outer, &beyond, &adapter] {
            insert_function(&mut session, function).unwrap();
        }
        for (from, to) in [
            (adapter.id.as_str(), changed.id.as_str()),
            (caller.id.as_str(), changed.id.as_str()),
            (outer.id.as_str(), caller.id.as_str()),
            (beyond.id.as_str(), outer.id.as_str()),
        ] {
            insert_edge(
                &mut session,
                &Edge::new(from, to, EdgeKind::Calls, 1000, "test"),
            )
            .unwrap();
        }
        session.commit().unwrap();
        drop(store);

        let changed_files = vec![changed_file.path.clone()];
        let query = GraphImpactQuery {
            repo_root: root.path(),
            changed_files: &changed_files,
            mode: GraphImpactMode::Calls,
            max_results: GRAPH_IMPACT_RESULT_LIMIT,
            max_depth: 2,
            max_nodes: GRAPH_IMPACT_MAX_NODES,
        };
        let provider = GraphStoreImpactProvider;
        let first = provider.lookup(&query);
        let second = provider.lookup(&query);

        assert_eq!(first, second, "caller ordering must be deterministic");
        assert_eq!(first.mode, GraphImpactMode::Calls);
        assert_eq!(first.status, GraphImpactStatus::Ready);
        assert_eq!(
            first.impacted_paths,
            vec![
                "src/adapter.rs".to_string(),
                "src/service.rs".to_string(),
                "src/api.rs".to_string()
            ]
        );
        assert_eq!(
            first.chains,
            vec![
                GraphImpactChain {
                    changed_file: "src/core.rs".into(),
                    caller_file: "src/adapter.rs".into(),
                    depth: 1,
                },
                GraphImpactChain {
                    changed_file: "src/core.rs".into(),
                    caller_file: "src/service.rs".into(),
                    depth: 1,
                },
                GraphImpactChain {
                    changed_file: "src/core.rs".into(),
                    caller_file: "src/api.rs".into(),
                    depth: 2,
                },
            ]
        );
        assert_eq!(first.visited_nodes, 4);
        assert!(
            first.truncated,
            "the depth-three caller must mark truncation"
        );

        let node_limited = provider.lookup(&GraphImpactQuery {
            max_nodes: 2,
            ..query
        });
        assert_eq!(node_limited.impacted_paths, vec!["src/adapter.rs"]);
        assert_eq!(node_limited.visited_nodes, 2);
        assert!(node_limited.truncated);
    }

    #[test]
    fn tests_edges_project_unusual_test_paths_for_calls_and_imports() {
        use aethyme_engine::model::edge::Edge;
        use aethyme_engine::model::file::{FileNode, FileRole};
        use aethyme_engine::model::function::FunctionNode;
        use aethyme_engine::model::intern::InternedStr;
        use aethyme_engine::store::redb::graph_store::{
            GraphStore, insert_edge, insert_file, insert_function,
        };

        fn file(path: &str, language: &str, role: FileRole) -> FileNode {
            FileNode::new(
                "Repo",
                path,
                Some(language.into()),
                role,
                10,
                100,
                false,
                None,
            )
        }

        fn function(file: &FileNode, name: &str, language: &str) -> FunctionNode {
            FunctionNode::new(
                "Repo",
                InternedStr::from(file.id.clone()),
                InternedStr::from(file.path.clone()),
                None,
                None,
                InternedStr::from(language),
                InternedStr::from(name),
                1,
                InternedStr::from(format!("fn {name}()")),
            )
        }

        let root = tempfile::tempdir().unwrap();
        let store = GraphStore::open(root.path()).unwrap();
        let changed_file = file("src/core.rs", "rust", FileRole::Source);
        let unusual_test_file = file("qa/contract_checks.py", "python", FileRole::Test);
        let reverse_link_file = file("qa/reverse_links.py", "python", FileRole::Test);
        let changed = function(&changed_file, "changed", "rust");
        let test = function(&unusual_test_file, "checks_contract", "python");
        let reverse_link = function(&reverse_link_file, "not_a_test", "python");
        let mut session = store.begin_index().unwrap();
        insert_file(&mut session, &changed_file).unwrap();
        insert_file(&mut session, &unusual_test_file).unwrap();
        insert_file(&mut session, &reverse_link_file).unwrap();
        insert_function(&mut session, &changed).unwrap();
        insert_function(&mut session, &test).unwrap();
        insert_function(&mut session, &reverse_link).unwrap();
        insert_edge(
            &mut session,
            &Edge::new(
                test.id.as_str(),
                changed.id.as_str(),
                EdgeKind::Tests,
                1000,
                "test",
            ),
        )
        .unwrap();
        insert_edge(
            &mut session,
            &Edge::new(
                changed.id.as_str(),
                reverse_link.id.as_str(),
                EdgeKind::Tests,
                1000,
                "test",
            ),
        )
        .unwrap();
        session.commit().unwrap();
        drop(store);

        let changed_files = vec![changed_file.path.clone()];
        let provider = GraphStoreImpactProvider;
        for mode in [GraphImpactMode::Calls, GraphImpactMode::Imports] {
            let lookup = provider.lookup(&GraphImpactQuery {
                repo_root: root.path(),
                changed_files: &changed_files,
                mode,
                max_results: GRAPH_IMPACT_RESULT_LIMIT,
                max_depth: GRAPH_IMPACT_MAX_DEPTH,
                max_nodes: GRAPH_IMPACT_MAX_NODES,
            });
            assert_eq!(lookup.status, GraphImpactStatus::Ready);
            assert_eq!(lookup.test_paths, vec!["qa/contract_checks.py"]);
            assert_eq!(
                impact_set(&lookup, &changed_files, mode).tests,
                vec!["qa/contract_checks.py"]
            );
            let serialized = serde_json::to_value(&lookup).unwrap();
            assert!(serialized.get("test_paths").is_none());
            assert!(!lookup.truncated);
        }
    }

    #[test]
    fn warm_graph_compares_calls_and_imports_frontiers_and_reports_mode() {
        use aethyme_engine::model::edge::Edge;
        use aethyme_engine::model::file::{FileNode, FileRole};
        use aethyme_engine::store::redb::graph_store::{insert_edge, insert_file};

        fn file(path: &str) -> FileNode {
            FileNode::new(
                "Repo",
                path,
                Some("rust".into()),
                FileRole::Source,
                10,
                100,
                false,
                None,
            )
        }

        let root = tempfile::tempdir().unwrap();
        let store = GraphStore::open(root.path()).unwrap();
        let changed_file = file("src/core.rs");
        let adapter_file = file("src/adapter.rs");
        let caller_file = file("src/service.rs");
        let outer_file = file("src/api.rs");
        let beyond_file = file("src/bin.rs");
        let mut session = store.begin_index().unwrap();
        for file in [
            &changed_file,
            &adapter_file,
            &caller_file,
            &outer_file,
            &beyond_file,
        ] {
            insert_file(&mut session, file).unwrap();
        }
        for (from, to) in [
            (adapter_file.id.as_str(), changed_file.id.as_str()),
            (caller_file.id.as_str(), changed_file.id.as_str()),
            (outer_file.id.as_str(), caller_file.id.as_str()),
            (beyond_file.id.as_str(), outer_file.id.as_str()),
        ] {
            insert_edge(
                &mut session,
                &Edge::new(from, to, EdgeKind::Imports, 1000, "test"),
            )
            .unwrap();
        }
        session.commit().unwrap();
        drop(store);

        let changed_files = vec![changed_file.path.clone()];
        let provider = GraphStoreImpactProvider;
        let calls = provider.lookup(&GraphImpactQuery {
            repo_root: root.path(),
            changed_files: &changed_files,
            mode: GraphImpactMode::Calls,
            max_results: GRAPH_IMPACT_RESULT_LIMIT,
            max_depth: 2,
            max_nodes: GRAPH_IMPACT_MAX_NODES,
        });
        let imports = provider.lookup(&GraphImpactQuery {
            mode: GraphImpactMode::Imports,
            ..GraphImpactQuery {
                repo_root: root.path(),
                changed_files: &changed_files,
                mode: GraphImpactMode::Calls,
                max_results: GRAPH_IMPACT_RESULT_LIMIT,
                max_depth: 2,
                max_nodes: GRAPH_IMPACT_MAX_NODES,
            }
        });

        assert_eq!(calls.status, GraphImpactStatus::Ready);
        assert_eq!(calls.mode, GraphImpactMode::Calls);
        assert!(calls.impacted_paths.is_empty());
        assert_eq!(imports.status, GraphImpactStatus::Ready);
        assert_eq!(imports.mode, GraphImpactMode::Imports);
        assert_eq!(
            imports.impacted_paths,
            vec![
                "src/adapter.rs".to_string(),
                "src/service.rs".to_string(),
                "src/api.rs".to_string()
            ]
        );
        assert_eq!(
            imports.chains,
            vec![
                GraphImpactChain {
                    changed_file: "src/core.rs".into(),
                    caller_file: "src/adapter.rs".into(),
                    depth: 1,
                },
                GraphImpactChain {
                    changed_file: "src/core.rs".into(),
                    caller_file: "src/service.rs".into(),
                    depth: 1,
                },
                GraphImpactChain {
                    changed_file: "src/core.rs".into(),
                    caller_file: "src/api.rs".into(),
                    depth: 2,
                },
            ]
        );
        assert!(
            imports.truncated,
            "the depth-three importer must mark truncation"
        );
        assert!(
            imports
                .explanation
                .contains("incoming Imports and Tests edges")
        );
    }

    fn symbol_import_fixture() -> tempfile::TempDir {
        use aethyme_engine::model::{
            class::ClassNode,
            edge::Edge,
            file::{FileNode, FileRole},
            function::FunctionNode,
            intern::InternedStr,
        };
        use aethyme_engine::store::redb::graph_store::{
            insert_class, insert_edge, insert_file, insert_function,
        };
        let root = tempfile::tempdir().unwrap();
        let store = GraphStore::open(root.path()).unwrap();
        let files = [
            "src/core.rs",
            "src/adapter.rs",
            "src/service.rs",
            "src/classes.rs",
            "src/core.rs.other",
            "src/unrelated.rs",
            "qa/contract_checks.rs",
        ]
        .map(|path| {
            FileNode::new(
                "Repo",
                path,
                Some("rust".into()),
                FileRole::Source,
                10,
                100,
                false,
                None,
            )
        });
        let function = |file: &FileNode, name: &str| {
            FunctionNode::new(
                "Repo",
                InternedStr::from(file.id.clone()),
                InternedStr::from(file.path.clone()),
                None,
                None,
                "rust".into(),
                name.into(),
                1,
                format!("fn {name}()").into(),
            )
        };
        let core = function(&files[0], "helper");
        let adapter = function(&files[1], "adapt");
        let sibling = function(&files[4], "unrelated");
        let test = function(&files[6], "contract_check");
        let class = ClassNode::new(
            "Repo",
            files[0].id.clone().into(),
            files[0].path.clone().into(),
            None,
            "rust".into(),
            "Thing".into(),
            2,
            "struct Thing".into(),
        );
        let mut index = store.begin_index().unwrap();
        for file in &files {
            insert_file(&mut index, file).unwrap();
        }
        for node in [&core, &adapter, &sibling, &test] {
            insert_function(&mut index, node).unwrap();
        }
        insert_class(&mut index, &class).unwrap();
        for (source, target, kind) in [
            (files[1].id.as_str(), core.id.as_str(), EdgeKind::Imports),
            (files[3].id.as_str(), class.id.as_str(), EdgeKind::Imports),
            (files[2].id.as_str(), adapter.id.as_str(), EdgeKind::Imports),
            (
                files[0].id.as_str(),
                files[2].id.as_str(),
                EdgeKind::Imports,
            ),
            (files[5].id.as_str(), sibling.id.as_str(), EdgeKind::Imports),
            (test.id.as_str(), adapter.id.as_str(), EdgeKind::Tests),
        ] {
            insert_edge(
                &mut index,
                &Edge::new(source, target, kind, 1000, "fixture"),
            )
            .unwrap();
        }
        index.commit().unwrap();
        drop(store);
        root
    }

    fn symbol_import_lookup(
        root: &Path,
        depth: usize,
        nodes: usize,
        results: usize,
    ) -> GraphImpactLookup {
        GraphStoreImpactProvider.lookup(&GraphImpactQuery {
            repo_root: root,
            changed_files: &["src/core.rs".into()],
            mode: GraphImpactMode::Imports,
            max_depth: depth,
            max_nodes: nodes,
            max_results: results,
        })
    }

    #[test]
    fn imports_follow_function_and_class_targets_with_cycles_tests_and_exact_paths() {
        let root = symbol_import_fixture();
        let first = symbol_import_lookup(root.path(), 4, 64, 16);
        let second = symbol_import_lookup(root.path(), 4, 64, 16);
        assert_eq!(first.status, GraphImpactStatus::Ready);
        assert_eq!(first.chains, second.chains);
        assert_eq!(first.visited_nodes, second.visited_nodes);
        assert!(!first.truncated, "{}", first.explanation);
        assert_eq!(
            first
                .impacted_paths
                .iter()
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(["src/adapter.rs", "src/classes.rs", "src/service.rs"])
        );
        for chain in first.chains {
            assert_eq!(chain.changed_file, "src/core.rs");
            assert_eq!(
                chain.depth,
                if chain.caller_file == "src/service.rs" {
                    2
                } else {
                    1
                }
            );
        }
        assert_eq!(first.test_paths, vec!["qa/contract_checks.rs"]);
    }

    #[test]
    fn imports_report_incomplete_depth_node_result_and_missing_seed_bounds() {
        let root = symbol_import_fixture();
        let depth = symbol_import_lookup(root.path(), 1, 64, 16);
        assert!(depth.truncated);
        assert!(
            !depth
                .impacted_paths
                .iter()
                .any(|path| path == "src/service.rs")
        );
        for (max_depth, max_nodes, max_results) in [(0, 64, 16), (4, 0, 16), (4, 1, 16), (4, 64, 0)]
        {
            let lookup = symbol_import_lookup(root.path(), max_depth, max_nodes, max_results);
            assert!(lookup.truncated);
            assert!(lookup.impacted_paths.is_empty());
            assert!(lookup.visited_nodes <= max_nodes);
            assert!(lookup.test_paths.len() <= max_results);
        }
        let changed = (0..8)
            .map(|n| format!("absent/{n}.rs"))
            .chain(std::iter::once("src/core.rs".into()))
            .collect::<Vec<_>>();
        let missing = GraphStoreImpactProvider.lookup(&GraphImpactQuery {
            repo_root: root.path(),
            changed_files: &changed,
            mode: GraphImpactMode::Imports,
            max_depth: 4,
            max_nodes: 8,
            max_results: 16,
        });
        assert!(missing.truncated);
        assert_eq!(
            missing.visited_nodes, 0,
            "missing paths must consume lookup allowance"
        );
        assert!(missing.impacted_paths.is_empty());
    }

    #[test]
    fn imports_do_not_report_changed_files_omitted_by_the_lookup_budget() {
        let root = symbol_import_fixture();
        let changed = std::iter::once("src/core.rs".to_string())
            .chain((0..7).map(|n| format!("src/czzz{n}.rs")))
            .chain(std::iter::once("src/service.rs".into()))
            .collect::<Vec<_>>();
        let lookup = GraphStoreImpactProvider.lookup(&GraphImpactQuery {
            repo_root: root.path(),
            changed_files: &changed,
            mode: GraphImpactMode::Imports,
            max_depth: 4,
            max_nodes: 8,
            max_results: 16,
        });
        assert!(lookup.truncated);
        assert!(
            lookup
                .impacted_paths
                .iter()
                .any(|path| path == "src/adapter.rs")
        );
        assert!(
            !lookup
                .impacted_paths
                .iter()
                .any(|path| path == "src/service.rs"),
            "changed paths are never importer results, even if not seeded"
        );
    }

    #[test]
    fn imports_invalid_file_endpoints_are_partial_instead_of_silently_empty() {
        use aethyme_engine::model::{
            edge::Edge,
            file::{FileNode, FileRole},
            function::FunctionNode,
        };
        use aethyme_engine::store::redb::graph_store::{insert_edge, insert_file, insert_function};
        for endpoint in ["missing", "function", "unsafe"] {
            let root = tempfile::tempdir().unwrap();
            let store = GraphStore::open(root.path()).unwrap();
            let source = FileNode::new(
                "Repo",
                "src/core.rs",
                Some("rust".into()),
                FileRole::Source,
                1,
                1,
                false,
                None,
            );
            let mut index = store.begin_index().unwrap();
            insert_file(&mut index, &source).unwrap();
            let importer_id = match endpoint {
                "function" => {
                    let function = FunctionNode::new(
                        "Repo",
                        source.id.clone().into(),
                        source.path.clone().into(),
                        None,
                        None,
                        "rust".into(),
                        "bad".into(),
                        1,
                        "fn bad()".into(),
                    );
                    insert_function(&mut index, &function).unwrap();
                    function.id.to_string()
                }
                "unsafe" => {
                    let file = FileNode::new(
                        "Repo",
                        "../escape.rs",
                        Some("rust".into()),
                        FileRole::Source,
                        1,
                        1,
                        false,
                        None,
                    );
                    insert_file(&mut index, &file).unwrap();
                    file.id.to_string()
                }
                _ => "missing:file:endpoint".into(),
            };
            insert_edge(
                &mut index,
                &Edge::new(
                    &importer_id,
                    source.id.as_str(),
                    EdgeKind::Imports,
                    1000,
                    "fixture",
                ),
            )
            .unwrap();
            index.commit().unwrap();
            drop(store);
            let lookup = symbol_import_lookup(root.path(), 4, 64, 16);
            assert!(
                lookup.truncated,
                "invalid {endpoint} endpoint must not appear complete"
            );
            assert!(lookup.impacted_paths.is_empty());
        }
    }

    #[test]
    fn imports_exact_subject_budget_does_not_requery_already_seeded_functions() {
        use aethyme_engine::model::{
            file::{FileNode, FileRole},
            function::FunctionNode,
        };
        use aethyme_engine::store::redb::graph_store::{insert_file, insert_function};
        let root = tempfile::tempdir().unwrap();
        let store = GraphStore::open(root.path()).unwrap();
        let file = FileNode::new(
            "Repo",
            "src/core.rs",
            Some("rust".into()),
            FileRole::Source,
            1,
            1,
            false,
            None,
        );
        let function = FunctionNode::new(
            "Repo",
            file.id.clone().into(),
            file.path.clone().into(),
            None,
            None,
            "rust".into(),
            "helper".into(),
            1,
            "fn helper()".into(),
        );
        let mut index = store.begin_index().unwrap();
        insert_file(&mut index, &file).unwrap();
        insert_function(&mut index, &function).unwrap();
        index.commit().unwrap();
        drop(store);
        let lookup = symbol_import_lookup(root.path(), 4, 2, 16);
        assert_eq!(lookup.visited_nodes, 2);
        assert!(!lookup.truncated);
        assert!(lookup.impacted_paths.is_empty());
    }

    fn document_fixture() -> tempfile::TempDir {
        use aethyme_engine::model::{
            class::ClassNode,
            doc::DocNode,
            edge::Edge,
            file::{FileNode, FileRole},
            function::FunctionNode,
            intern::InternedStr,
        };
        use aethyme_engine::store::redb::graph_store::{
            insert_class, insert_doc, insert_edge, insert_file, insert_function,
        };
        use aethyme_graph_storage::write_coverage_artifacts;
        let root = covered_root_without_tests_coverage("revision-a", "calls");
        let mut coverage = read_coverage(root.path()).unwrap();
        coverage.edge_counts_by_kind.clear();
        coverage.edge_counts_by_kind.insert("documents".into(), 5);
        write_coverage_artifacts(root.path(), &coverage, &[]).unwrap();
        let store = GraphStore::open(root.path()).unwrap();
        let source = FileNode::new(
            "Repo",
            "src/core.rs",
            Some("rust".into()),
            FileRole::Source,
            10,
            100,
            false,
            None,
        );
        let sibling = FileNode::new(
            "Repo",
            "src/core.rs.other",
            Some("rust".into()),
            FileRole::Source,
            10,
            100,
            false,
            None,
        );
        let function = FunctionNode::new(
            "Repo",
            InternedStr::from(source.id.clone()),
            InternedStr::from(source.path.clone()),
            None,
            None,
            "rust".into(),
            "answer".into(),
            1,
            "fn answer()".into(),
        );
        let class = ClassNode::new(
            "Repo",
            InternedStr::from(source.id.clone()),
            InternedStr::from(source.path.clone()),
            None,
            "rust".into(),
            "Thing".into(),
            2,
            "struct Thing".into(),
        );
        let mut index = store.begin_index().unwrap();
        insert_file(&mut index, &source).unwrap();
        insert_file(&mut index, &sibling).unwrap();
        insert_function(&mut index, &function).unwrap();
        insert_class(&mut index, &class).unwrap();
        for (path, target) in [
            ("docs/file.md", source.id.as_str()),
            ("docs/function.md", function.id.as_str()),
            ("docs/class.md", class.id.as_str()),
            ("docs/sibling.md", sibling.id.as_str()),
        ] {
            let doc = DocNode::new("Repo", "fixture", path, "Guide", "markdown", None);
            insert_doc(&mut index, &doc).unwrap();
            insert_edge(
                &mut index,
                &Edge::new(&doc.id, target, EdgeKind::Documents, 1000, "fixture"),
            )
            .unwrap();
            // A duplicate document path linked to two subjects remains one result.
            if path == "docs/function.md" {
                insert_edge(
                    &mut index,
                    &Edge::new(
                        &doc.id,
                        source.id.as_str(),
                        EdgeKind::Documents,
                        1000,
                        "fixture",
                    ),
                )
                .unwrap();
            }
        }
        // A reverse-direction link is not evidence that this doc describes source.
        let reverse = DocNode::new(
            "Repo",
            "fixture",
            "docs/reverse.md",
            "Reverse",
            "markdown",
            None,
        );
        insert_doc(&mut index, &reverse).unwrap();
        insert_edge(
            &mut index,
            &Edge::new(
                source.id.as_str(),
                &reverse.id,
                EdgeKind::Documents,
                1000,
                "fixture",
            ),
        )
        .unwrap();
        index.commit().unwrap();
        drop(store);
        root
    }

    #[test]
    fn documents_consumer_covers_file_function_and_class_subjects() {
        let root = document_fixture();
        let paths = vec!["src/core.rs".into()];
        let report = revision_bound_impact_report(
            root.path(),
            "revision-a",
            "revision-a",
            &paths,
            GraphImpactMode::Documents,
            128,
            &GraphStoreImpactProvider,
        )
        .unwrap();
        assert_eq!(
            report.status,
            GraphImpactContractStatus::Complete,
            "{report:?}"
        );
        assert_eq!(
            report.impact.documents,
            vec!["docs/class.md", "docs/file.md", "docs/function.md"]
        );
        assert!(report.impact.callers.is_empty());
        assert!(report.impact.importers.is_empty());
        assert!(report.coverage.missing_edge_kinds.is_empty());
        assert!(report.impact.tests.is_empty());
        let again = revision_bound_impact_report(
            root.path(),
            "revision-a",
            "revision-a",
            &paths,
            GraphImpactMode::Documents,
            128,
            &GraphStoreImpactProvider,
        )
        .unwrap();
        assert_eq!(report, again);
        let envelope = crate::impact_analysis_envelope(&GraphImpactReport {
            repository: GraphImpactRepository {
                root: "fixture".into(),
                revision: "a".repeat(40),
            },
            ..report
        })
        .unwrap();
        let result: serde_json::Value =
            serde_json::from_slice(&envelope.result.unwrap().to_canonical_bytes()).unwrap();
        assert_eq!(
            result["documents"],
            serde_json::json!(["docs/class.md", "docs/file.md", "docs/function.md"])
        );
    }

    #[test]
    fn documents_limits_and_missing_subjects_are_not_complete_empty_results() {
        let root = document_fixture();
        let paths = vec!["src/core.rs".into()];
        for (nodes, results, depth) in [(1, 64, 2), (128, 1, 2), (128, 64, 0)] {
            let lookup = GraphStoreImpactProvider.lookup(&GraphImpactQuery {
                repo_root: root.path(),
                changed_files: &paths,
                mode: GraphImpactMode::Documents,
                max_nodes: nodes,
                max_results: results,
                max_depth: depth,
            });
            assert!(lookup.truncated, "{lookup:?}");
            assert!(lookup.visited_nodes <= nodes, "{lookup:?}");
            assert!(lookup.impacted_paths.len() <= results);
        }
        let report = revision_bound_impact_report(
            root.path(),
            "revision-a",
            "revision-a",
            &["deleted.rs".into()],
            GraphImpactMode::Documents,
            128,
            &GraphStoreImpactProvider,
        )
        .unwrap();
        assert_eq!(report.status, GraphImpactContractStatus::Partial);
        assert!(report.impact.documents.is_empty());
        assert!(report.limits.truncated);
    }

    #[test]
    fn documents_missing_paths_consume_the_seed_lookup_budget() {
        let root = document_fixture();
        let query = |paths: &[String]| {
            GraphStoreImpactProvider.lookup(&GraphImpactQuery {
                repo_root: root.path(),
                changed_files: paths,
                mode: GraphImpactMode::Documents,
                max_nodes: 8,
                max_results: 64,
                max_depth: 2,
            })
        };
        let positive = query(&["src/core.rs".into()]);
        assert!(!positive.impacted_paths.is_empty(), "{positive:?}");
        let mut paths = (0..8)
            .map(|index| format!("absent/{index}.rs"))
            .collect::<Vec<_>>();
        paths.push("src/core.rs".into());
        let bounded = query(&paths);
        assert_eq!(bounded.status, GraphImpactStatus::Ready);
        assert!(bounded.truncated, "{bounded:?}");
        assert!(
            bounded.impacted_paths.is_empty(),
            "late indexed subjects must not be queried: {bounded:?}"
        );
        assert_eq!(bounded.visited_nodes, 0);
    }

    #[test]
    fn documents_invalid_endpoints_preserve_partial_status() {
        use aethyme_engine::model::{
            edge::Edge,
            file::{FileNode, FileRole},
        };
        use aethyme_engine::store::redb::graph_store::{insert_edge, insert_file};
        let root = document_fixture();
        let store = GraphStore::open(root.path()).unwrap();
        let file = FileNode::new(
            "Repo",
            "src/core.rs",
            Some("rust".into()),
            FileRole::Source,
            10,
            100,
            false,
            None,
        );
        let foreign = FileNode::new(
            "Repo",
            "foreign.md",
            None,
            FileRole::Source,
            10,
            100,
            false,
            None,
        );
        let mut index = store.begin_index().unwrap();
        insert_file(&mut index, &foreign).unwrap();
        insert_edge(
            &mut index,
            &Edge::new(
                &foreign.id,
                &file.id,
                EdgeKind::Documents,
                1000,
                "invalid-endpoint",
            ),
        )
        .unwrap();
        index.commit().unwrap();
        drop(store);
        let report = revision_bound_impact_report(
            root.path(),
            "revision-a",
            "revision-a",
            &["src/core.rs".into()],
            GraphImpactMode::Documents,
            128,
            &GraphStoreImpactProvider,
        )
        .unwrap();
        assert_eq!(report.status, GraphImpactContractStatus::Partial);
        assert_eq!(
            report.impact.documents,
            vec!["docs/class.md", "docs/file.md", "docs/function.md"]
        );
        assert!(report.limits.truncated);
    }

    #[test]
    fn documents_stale_revision_withholds_observed_paths() {
        let root = document_fixture();
        let report = revision_bound_impact_report(
            root.path(),
            "revision-b",
            "revision-b",
            &["src/core.rs".into()],
            GraphImpactMode::Documents,
            128,
            &GraphStoreImpactProvider,
        )
        .unwrap();
        assert_eq!(report.status, GraphImpactContractStatus::Stale);
        assert!(report.impact.documents.is_empty());
    }

    #[test]
    fn documents_require_document_coverage_without_requiring_test_coverage() {
        let root = covered_root_without_tests_coverage("revision-a", "calls");
        let mut coverage = read_coverage(root.path()).unwrap();
        assert_eq!(
            missing_edge_kinds(&coverage, GraphImpactMode::Documents),
            vec!["documents"]
        );
        coverage.edge_counts_by_kind.insert("documents".into(), 0);
        assert!(missing_edge_kinds(&coverage, GraphImpactMode::Documents).is_empty());
        assert_eq!(
            GraphImpactMode::parse("documents"),
            Some(GraphImpactMode::Documents)
        );
    }

    #[test]
    fn diff_parser_accepts_name_status_and_structured_inputs() {
        assert_eq!(
            parse_diff_text("M\tsrc/app.rs\n\nsrc/app.rs\ntests/app.rs\n").unwrap(),
            vec!["src/app.rs".to_string(), "tests/app.rs".to_string()]
        );
        assert_eq!(
            parse_diff_text(r#"{"changed_files":["Cargo.toml","src/lib.rs"]}"#).unwrap(),
            vec!["Cargo.toml".to_string(), "src/lib.rs".to_string()]
        );
        assert!(matches!(
            parse_diff_text("../outside.rs"),
            Err(GraphImpactContractError::UnsafePath { .. })
        ));
    }

    #[derive(Clone)]
    struct FixedImpactProvider {
        lookup: GraphImpactLookup,
    }

    impl GraphImpactProvider for FixedImpactProvider {
        fn name(&self) -> &str {
            "fixed-fixture"
        }

        fn lookup(&self, _query: &GraphImpactQuery<'_>) -> GraphImpactLookup {
            self.lookup.clone()
        }
    }

    fn covered_root(revision: &str, edge_kind: &str) -> tempfile::TempDir {
        covered_root_with_tests_coverage(revision, edge_kind, true)
    }

    fn covered_root_without_tests_coverage(revision: &str, edge_kind: &str) -> tempfile::TempDir {
        covered_root_with_tests_coverage(revision, edge_kind, false)
    }

    fn covered_root_with_tests_coverage(
        revision: &str,
        edge_kind: &str,
        include_tests_coverage: bool,
    ) -> tempfile::TempDir {
        use aethyme_engine::store::redb::graph_store::{GraphStore, RepoMetadata};
        use aethyme_graph_storage::write_coverage_artifacts;

        let root = tempfile::tempdir().unwrap();
        let mut coverage = GraphCoverage::unavailable("fixture-engine");
        coverage.available = true;
        coverage.source_revision = Some(revision.into());
        coverage.indexed_revision = Some(revision.into());
        coverage.source_tree_sha256 = Some("tree".into());
        coverage.indexed_tree_sha256 = Some("tree".into());
        coverage.coverage_mode = "complete".into();
        coverage.safe_to_use = true;
        coverage.gaps.clear();
        coverage.files.parsed = 1;
        coverage
            .by_language
            .insert("rust".into(), Default::default());
        coverage.edge_counts_by_kind.insert(edge_kind.into(), 1);
        if include_tests_coverage {
            coverage
                .edge_counts_by_kind
                .entry("tests".into())
                .or_insert(0);
        }
        assert_eq!(coverage.edge_counts_by_kind.get("calls"), Some(&1));
        assert_eq!(
            coverage.edge_counts_by_kind.get("tests").copied(),
            include_tests_coverage.then_some(0)
        );
        assert!(!coverage.edge_counts_by_kind.contains_key("Calls"));
        assert!(!coverage.edge_counts_by_kind.contains_key("Tests"));
        write_coverage_artifacts(root.path(), &coverage, &[]).unwrap();

        // The production provider rejects graph fragments newer than the
        // graph store. Finalize metadata after writing the synthetic coverage
        // artifact so this fixture tests coverage semantics, not write order.
        let store = GraphStore::open(root.path()).unwrap();
        store
            .set_repo_metadata(&RepoMetadata {
                root_path: root.path().display().to_string(),
                commit_hash: Some(revision.into()),
                indexed_at_unix: 0,
                file_count: 1,
                languages: vec!["rust".into()],
            })
            .unwrap();
        drop(store);
        root
    }

    #[test]
    fn revision_contract_requires_tests_relationship_coverage() {
        let mut coverage = GraphCoverage::unavailable("fixture-engine");
        coverage.edge_counts_by_kind.insert("calls".into(), 0);

        assert_eq!(
            missing_edge_kinds(&coverage, GraphImpactMode::Calls),
            vec!["tests".to_string()]
        );
    }

    #[test]
    fn revision_contract_marks_missing_tests_coverage_partial() {
        use aethyme_graph_storage::read_coverage;

        let root = covered_root_without_tests_coverage("abc", "calls");
        let coverage = read_coverage(root.path()).unwrap();
        assert_eq!(coverage.edge_counts_by_kind.get("calls"), Some(&1));
        assert!(!coverage.edge_counts_by_kind.contains_key("Calls"));
        assert!(!coverage.edge_counts_by_kind.contains_key("tests"));

        let report = revision_bound_impact_report(
            root.path(),
            "abc",
            "abc",
            &["src/leaf.rs".into()],
            GraphImpactMode::Calls,
            8,
            &GraphStoreImpactProvider,
        )
        .unwrap();
        assert_eq!(report.status, GraphImpactContractStatus::Partial);
        assert_eq!(
            report.coverage.missing_edge_kinds,
            vec!["tests".to_string()]
        );
    }

    #[test]
    fn revision_contract_distinguishes_complete_empty_from_unavailable() {
        let root = covered_root("abc", "calls");
        let report = revision_bound_impact_report(
            root.path(),
            "abc",
            "abc",
            &["src/leaf.rs".into()],
            GraphImpactMode::Calls,
            8,
            &GraphStoreImpactProvider,
        )
        .unwrap();
        assert_eq!(report.status, GraphImpactContractStatus::Complete);
        assert_eq!(report.confidence, GraphImpactConfidence::High);
        assert!(report.impact.callers.is_empty());
        assert!(
            report
                .explanations
                .iter()
                .any(|line| line.contains("complete empty"))
        );

        let missing = tempfile::tempdir().unwrap();
        let unavailable = revision_bound_impact_report(
            missing.path(),
            "abc",
            "abc",
            &["src/leaf.rs".into()],
            GraphImpactMode::Calls,
            8,
            &GraphStoreImpactProvider,
        )
        .unwrap();
        assert_eq!(unavailable.status, GraphImpactContractStatus::Unavailable);
        assert!(unavailable.impact.callers.is_empty());
    }

    #[test]
    fn revision_contract_withholds_stale_paths_and_marks_truncation() {
        let stale_root = covered_root("old", "calls");
        let stale = revision_bound_impact_report(
            stale_root.path(),
            "new",
            "new",
            &["src/core.rs".into()],
            GraphImpactMode::Calls,
            8,
            &FixedImpactProvider {
                lookup: GraphImpactLookup::ready(vec!["src/service.rs".into()], false, "fixture"),
            },
        )
        .unwrap();
        assert_eq!(stale.status, GraphImpactContractStatus::Stale);
        assert!(stale.impact.callers.is_empty());

        let root = covered_root("abc", "calls");
        let truncated = revision_bound_impact_report(
            root.path(),
            "abc",
            "abc",
            &["src/core.rs".into()],
            GraphImpactMode::Calls,
            2,
            &FixedImpactProvider {
                lookup: GraphImpactLookup::ready(
                    vec![
                        "tests/core.rs".into(),
                        "src/service.rs".into(),
                        "src/third.rs".into(),
                    ],
                    false,
                    "fixture",
                ),
            },
        )
        .unwrap();
        assert_eq!(truncated.status, GraphImpactContractStatus::Partial);
        assert_eq!(truncated.confidence, GraphImpactConfidence::Low);
        assert!(truncated.limits.truncated);
        assert_eq!(
            truncated.impact.callers,
            vec!["src/service.rs", "tests/core.rs"]
        );
        assert_eq!(truncated.impact.tests, vec!["tests/core.rs"]);
    }
}
