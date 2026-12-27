use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Instant;

use crate::model::area::AreaNode;
use crate::model::class::ClassNode;
use crate::model::config::{ConfigNode, ConfigValueLocation};
use crate::model::directory::DirectoryNode;
use crate::model::doc::DocNode;
use crate::model::edge::{Edge, EdgeKind};
use crate::model::file::{FileNode, FileRole};
use crate::model::function::FunctionNode;
use crate::model::graph::{GraphAnnotation, GraphNode, GraphNodeKind, NormalizedGraph};
use crate::model::intern::InternedStr;
use crate::model::risk::{RiskArea, RiskFlag, RiskLevel};
use crate::model::surface::{SurfaceKind, SurfaceNode};
use crate::model::symbol::{Symbol, SymbolKind};
use crate::model::unresolved::UnresolvedNode;
use crate::repo::{RepoFile, RepoSnapshot};
use aethyme_graph_schema::{
    Callable, EdgeKind as SchemaEdgeKind, Node, NonCodeFormat, SourceRange,
};
use aethyme_graph_storage::{Fragment, FragmentStore};
use aethyme_producers::{
    ConfigsProducer, DocsProducer, OverlayProducer, ProducerCtx, RepoFileView, RepoView,
    RisksProducer, StructureProducer,
};

mod annotations;
mod compat_edges;
mod compat_symbols;
mod construct;
mod construct_fragments;
#[cfg(test)]
mod crafted_tests;
mod edges;
mod file_roles;
mod fragment_files;
mod graph_build;
mod index_build;
mod labels;
mod lookups;
mod matching;
mod populate;
mod profile;
mod schema_classes;
mod schema_edges;
mod schema_functions;
mod schema_other;
mod stages;
use annotations::graph_annotations;
use compat_edges::{compatibility_area_edges, compatibility_overlay_edges};
use compat_symbols::{compatibility_area_id, compatibility_symbols};
use file_roles::{classify_config_type, classify_doc_type, classify_file_role};
use fragment_files::{collect_fragment_files, read_all_fragments, snapshot_from_files};
use graph_build::build_graph_with_profile;
use labels::{is_generated, leaf_name, non_code_format_label, optional_language};
use profile::{convert_risk_area, convert_risk_level};
use schema_classes::class_from_schema_node;
#[cfg(test)]
use schema_edges::schema_edge_kind_to_model;
use schema_edges::{schema_edge_to_model, schema_edge_to_model_with_repo};
use schema_functions::function_from_schema_node;
use schema_other::{surface_from_schema_node, unresolved_from_schema_node};
use stages::{push_stage, push_unique};

/// Pre-computed HashMap indexes for O(1) lookups on entity id → area_id and display string.
/// Built lazily via `OnceLock` on first access; not serialized (derived data).
///
/// `edges_in_by_target_id` is the inverted edge index that fixes the O(F × E)
/// scan in `function_usage_fact`: for each node id, store the indices into
/// `map.edges` of every incoming edge. Lookup becomes O(in_degree) instead of
/// O(|edges|). On MediaWiki this collapses `analyze-dead-code` from ~3 minutes
/// to ~seconds for the per-function caller scan.
#[derive(Debug, Clone)]
struct MapIndex {
    area_id_by_id: HashMap<String, Option<String>>,
    display_by_id: HashMap<String, String>,
    edges_in_by_target_id: HashMap<String, Vec<usize>>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RepositoryMap {
    pub snapshot: RepoSnapshot,
    pub areas: Vec<AreaNode>,
    pub directories: Vec<DirectoryNode>,
    pub files: Vec<FileNode>,
    pub classes: Vec<ClassNode>,
    pub functions: Vec<FunctionNode>,
    #[serde(default)]
    pub surfaces: Vec<SurfaceNode>,
    pub docs: Vec<DocNode>,
    pub configs: Vec<ConfigNode>,
    #[serde(default)]
    pub unresolved: Vec<UnresolvedNode>,
    pub symbols: Vec<Symbol>,
    pub edges: Vec<Edge>,
    pub risk_flags: Vec<RiskFlag>,
    pub graph: NormalizedGraph,
    #[serde(skip)]
    index: OnceLock<MapIndex>,
    /// Lazily-computed graph signals (boundary clarity, hidden coupling,
    /// parser visibility, etc). The computation walks 12k files × 3.8M
    /// edges in some assessments — `parser_visibility` alone is
    /// O(F · (F_func + F_class + E)) — so memoizing here turns repeated
    /// callers (anchors + scope + next during one task-localize call)
    /// into a single compute. The daemon benefits even more: one compute
    /// per daemon lifetime, free for every subsequent request.
    /// Not serialized (derived from the rest of the map).
    #[serde(skip)]
    signals: OnceLock<crate::graph::signals::GraphSignals>,
}

impl PartialEq for RepositoryMap {
    fn eq(&self, other: &Self) -> bool {
        self.snapshot == other.snapshot
            && self.areas == other.areas
            && self.directories == other.directories
            && self.files == other.files
            && self.classes == other.classes
            && self.functions == other.functions
            && self.surfaces == other.surfaces
            && self.docs == other.docs
            && self.configs == other.configs
            && self.unresolved == other.unresolved
            && self.symbols == other.symbols
            && self.edges == other.edges
            && self.risk_flags == other.risk_flags
            && self.graph == other.graph
    }
}

impl Eq for RepositoryMap {}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BuildStageProfile {
    pub name: String,
    pub duration_ms: u128,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RepositoryBuildProfile {
    pub total_duration_ms: u128,
    pub stages: Vec<BuildStageProfile>,
    pub repo_files: usize,
    pub source_files: usize,
    pub doc_files: usize,
    pub config_files: usize,
    pub areas: usize,
    pub directories: usize,
    pub classes: usize,
    pub functions: usize,
    pub docs: usize,
    pub configs: usize,
    pub graph_nodes: usize,
    pub graph_edges: usize,
    pub graph_annotations: usize,
    pub cache_hits: usize,
    pub cache_misses: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GraphBuildProfile {
    node_materialization_ms: u128,
    annotation_build_ms: u128,
    sort_ms: u128,
}

#[derive(Debug, Clone)]
struct FragmentFileInfo {
    path: String,
    language: Option<String>,
    byte_size: u64,
    content_hash: String,
}

/// Minimal [`RepoView`] backed by committed fragment paths.
struct FragmentFilesView {
    name: String,
    root_path: String,
    files: Vec<RepoFileView>,
}

use aethyme_producers::configs::is_operational_config_path;

#[cfg(test)]
fn ensure_test_fragments(root: &Path) -> Result<(), String> {
    if root.join(".aethyme").join("graph").is_dir() {
        return Ok(());
    }
    let canonical = root
        .canonicalize()
        .map_err(|err| format!("test repo canonicalize: {err}"))?;
    let repo_name = canonical
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("testrepo");
    aethyme_graph_storage::bootstrap_repo(&canonical, "test")
        .map_err(|err| format!("test repo bootstrap: {err}"))?;
    let ctx = aethyme_graph_indexer::IndexerContext::new(repo_name, canonical.clone(), "test")
        .map_err(|err| format!("test index context: {err}"))?;
    aethyme_graph_indexer::index_repo_to_disk(&ctx, &aethyme_graph_indexer::WalkOptions::default())
        .map_err(|err| format!("test index repo: {err}"))?;
    aethyme_graph_indexer::link_repo(&ctx).map_err(|err| format!("test link repo: {err}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{RepositoryMap, schema_edge_kind_to_model};
    use crate::model::class::ClassNode;
    use crate::model::edge::EdgeKind;
    use crate::model::function::FunctionNode;
    use aethyme_graph_schema::EdgeKind as SchemaEdgeKind;

    #[test]
    fn schema_tests_relationships_remain_distinct_in_the_runtime_model() {
        assert_eq!(
            schema_edge_kind_to_model(SchemaEdgeKind::Tests),
            EdgeKind::Tests
        );
        assert_eq!(
            schema_edge_kind_to_model(SchemaEdgeKind::Mocks),
            EdgeKind::References
        );
    }

    #[test]
    fn persisted_document_sections_remain_queryable_after_materialization() {
        use crate::store::redb::graph_store::GraphStore;
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("original-name");
        let relocated = temp.path().join("materialization-checkout");
        fs::create_dir(&original).unwrap();
        let root = original.as_path();
        fs::write(root.join("app.py"), "def answer():\n    return 42\n").unwrap();
        fs::write(root.join("README.md"),
            "# API\n\nUse `answer()`; [code](app.py#answer).\n\n# API\n\nAlso use `answer()`.\n\n# Narrative\n\nThe word answer alone is not a reference.\n").unwrap();
        // The real refresh/materialize path uses a differently named disposable
        // checkout. Existing fragments must keep working without source reindex.
        RepositoryMap::build_from_fragments(root).unwrap();
        fs::rename(&original, &relocated).unwrap();
        let root = relocated.as_path();
        let (map, _) = RepositoryMap::build_from_fragments(root).unwrap();
        let sections = map
            .docs
            .iter()
            .filter(|doc| doc.doc_type == "section")
            .collect::<Vec<_>>();
        assert_eq!(sections.len(), 3);
        assert!(sections.iter().all(|doc| doc.path == "README.md"));
        let ids = sections
            .iter()
            .map(|doc| doc.id.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            ids.len(),
            3,
            "same-heading sections keep distinct stable ids"
        );
        let target = map
            .functions
            .iter()
            .find(|function| function.name == "answer")
            .unwrap();
        let links = map
            .edges
            .iter()
            .filter(|edge| edge.kind == EdgeKind::Documents && edge.to == target.id)
            .collect::<Vec<_>>();
        assert_eq!(links.len(), 2);
        assert!(links.iter().all(|edge| ids.contains(edge.from.as_str())));
        let (again, _) = RepositoryMap::build_from_fragments(root).unwrap();
        assert_eq!(map.docs, again.docs);
        crate::index_store::materialize_graph_store(root, &map, "fixture").unwrap();
        let store = GraphStore::open_read_only(root).unwrap();
        let docs = store.docs_for(target.id.as_str()).unwrap();
        assert_eq!(docs.len(), 2);
        assert!(
            docs.iter()
                .all(|doc| doc.path == "README.md" && doc.title == "API")
        );
        for doc in docs {
            assert!(store.get_node(&doc.id).unwrap().is_some());
        }
    }

    #[test]
    fn persisted_configuration_values_remain_queryable_after_relocation() {
        use crate::store::redb::graph_store::GraphStore;
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("indexed-name");
        let relocated = temp.path().join("materialized-name");
        fs::create_dir_all(original.join("config")).unwrap();
        fs::write(original.join("app.py"), "def answer():\n    return 42\n").unwrap();
        fs::write(
            original.join("config/runtime.toml"),
            "[server]\nhandler = \"app.answer\"\nfallback = \"answer\"\n",
        )
        .unwrap();
        fs::write(
            original.join("config/runtime.json"),
            r#"{"handler":"app.answer","fallback":"answer"}"#,
        )
        .unwrap();
        RepositoryMap::build_from_fragments(&original).unwrap();
        fs::rename(&original, &relocated).unwrap();
        let (map, _) = RepositoryMap::build_from_fragments(&relocated).unwrap();
        let values = map
            .configs
            .iter()
            .filter(|config| config.value.is_some())
            .collect::<Vec<_>>();
        assert_eq!(values.len(), 4);
        assert!(values.iter().all(|config| {
            let value = config.value.as_ref().unwrap();
            value.start_line > 0
                && value.end_line >= value.start_line
                && value.value_hash.len() == 64
        }));
        let answer = map
            .functions
            .iter()
            .find(|function| function.name == "answer")
            .unwrap();
        let linked = crate::graph::navigation::configs_view(&map, answer.id.as_str());
        assert_eq!(
            linked.items.len(),
            2,
            "bare fallback text is not a symbol reference"
        );
        let mut files_only = map.clone();
        files_only.configs.retain(|config| config.value.is_none());
        assert_eq!(
            crate::graph::signals::evaluate_graph_signals(&map).config_hygiene,
            crate::graph::signals::evaluate_graph_signals(&files_only).config_hygiene,
            "addressable keys do not become duplicate configuration files"
        );
        let (again, _) = RepositoryMap::build_from_fragments(&relocated).unwrap();
        assert_eq!(map.configs, again.configs);
        crate::index_store::materialize_graph_store(&relocated, &map, "fixture").unwrap();
        let store = GraphStore::open_read_only(&relocated).unwrap();
        let overview = store.overview_v2(Default::default()).unwrap();
        assert_eq!(overview.configs.len(), 2);
        assert!(overview.configs.iter().all(|config| config.value.is_none()));
        let configs = store.configs_for(answer.id.as_str()).unwrap();
        assert_eq!(configs.len(), 2);
        let keys = configs
            .iter()
            .map(|config| config.value.as_ref().unwrap().config_path.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            keys,
            std::collections::BTreeSet::from(["handler", "server.handler"])
        );
        for config in configs {
            assert!(store.get_node(&config.id).unwrap().is_some());
        }
    }

    #[test]
    fn persisted_import_file_endpoints_survive_checkout_relocation() {
        use crate::store::redb::graph_store::GraphStore;
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("indexed-name");
        let relocated = temp.path().join("materialized-name");
        fs::create_dir_all(original.join("src")).unwrap();
        fs::write(
            original.join("src/store.rs"),
            "pub fn helper() -> u32 { 1 }\n",
        )
        .unwrap();
        fs::write(
            original.join("src/api.rs"),
            "use crate::store::helper;\npub fn caller() -> u32 { helper() }\n",
        )
        .unwrap();
        RepositoryMap::build_from_fragments(&original).unwrap();
        fs::rename(&original, &relocated).unwrap();
        let (map, _) = RepositoryMap::build_from_fragments(&relocated).unwrap();
        let importer = map
            .files
            .iter()
            .find(|file| file.path == "src/api.rs")
            .unwrap();
        let helper = map
            .functions
            .iter()
            .find(|function| function.name == "helper")
            .unwrap();
        let links = map
            .edges
            .iter()
            .filter(|edge| edge.kind == EdgeKind::Imports && edge.to == helper.id)
            .collect::<Vec<_>>();
        assert_eq!(
            links.len(),
            1,
            "the real linker resolves the named import to a Function"
        );
        assert_eq!(
            links[0].from.as_str(),
            importer.id.as_str(),
            "produced import sources must resolve to the runtime File, not an old schema id"
        );
        let (again, _) = RepositoryMap::build_from_fragments(&relocated).unwrap();
        assert_eq!(map.edges, again.edges);
        crate::index_store::materialize_graph_store(&relocated, &map, "fixture").unwrap();
        let store = GraphStore::open_read_only(&relocated).unwrap();
        let incoming = store.edges_to(helper.id.as_str()).unwrap();
        let imports = incoming
            .iter()
            .filter(|edge| edge.kind == EdgeKind::Imports)
            .collect::<Vec<_>>();
        assert_eq!(imports.len(), 1);
        let endpoint = store
            .node_display(imports[0].other.as_str())
            .unwrap()
            .unwrap();
        assert_eq!(endpoint.id, importer.id);
        assert_eq!(endpoint.path.as_deref(), Some("src/api.rs"));
    }

    #[test]
    fn build_map_creates_graph_layers() {
        let root = std::env::temp_dir().join("aethyme_engine_map_test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src/auth")).expect("create temp repo");
        fs::write(root.join("README.md"), "# Demo\n").expect("write readme");
        fs::write(
            root.join("src/auth/service.py"),
            "from app.core import token\nclass AuthService:\n    pass\n\ndef validate_token():\n    return True\n",
        )
        .expect("write source file");
        fs::write(root.join("src/auth/architecture.md"), "# Auth\n").expect("write docs");
        fs::write(root.join("Cargo.toml"), "[package]\nname = 'demo'\n").expect("write config");

        let map = RepositoryMap::build(&root).expect("build repository map");

        assert!(!map.directories.is_empty());
        assert!(
            map.functions
                .iter()
                .any(|function| function.name == "validate_token")
        );
        assert!(map.classes.iter().any(|class| class.name == "AuthService"));
        assert!(!map.docs.is_empty());
        assert!(!map.configs.is_empty());
        assert!(!map.graph.nodes.is_empty());
        assert!(
            map.risk_flags
                .iter()
                .any(|flag| flag.scope == "src/auth/service.py")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn build_with_profile_reports_stage_timings() {
        let root = std::env::temp_dir().join("aethyme_engine_profile_test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).expect("create temp repo");
        fs::write(root.join("README.md"), "# Demo\n").expect("write readme");
        fs::write(root.join("src/main.py"), "def run():\n    return True\n").expect("write source");

        let (map, profile) =
            RepositoryMap::build_with_profile(&root).expect("build repository map with profile");

        assert!(!profile.stages.is_empty());
        assert!(
            profile
                .stages
                .iter()
                .any(|stage| stage.name == "populate_from_fragments")
        );
        assert_eq!(profile.repo_files, map.snapshot.files.len());
        assert_eq!(profile.graph_nodes, map.graph.nodes.len());
        assert!(
            !root.join(".aethyme/parse_store.redb").exists(),
            "RepositoryMap builds must not recreate the deleted ParseStore"
        );

        let _ = fs::remove_dir_all(&root);
    }

    /// Regression: engine node ids were minted as
    /// `fn:{repo}:{path}:{name}` and `class:{repo}:{path}:{name}`, with
    /// no line or kind. Distinct symbols therefore collided: a method
    /// and a module-level function sharing a name, two `impl` blocks
    /// with the same method name, or `struct Foo` alongside `trait Foo`
    /// in one file all produced one id. The store's node insert is an
    /// upsert, so one symbol silently overwrote the other.
    ///
    /// Scope note: this fixes collisions the engine projection
    /// introduces. Two symbols that also collide *upstream* in the
    /// schema layer — same kind, same file, same name, which is what
    /// two `impl` blocks each declaring `fn new` produce, because the
    /// schema hash covers kind/repo/path/name and not line — are still
    /// merged before they reach this code. Changing that hash is a
    /// wire-format break for every committed fragment and is
    /// deliberately out of scope here.
    #[test]
    fn same_named_symbols_in_one_file_get_distinct_node_ids() {
        let root = std::env::temp_dir().join("aethyme_engine_id_collision_test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).expect("create temp repo");
        // `m` exists twice in this one file: once as a method of a
        // class, once as a module-level function. The schema layer
        // hashes the kind, so these are already distinct nodes and both
        // reach the projection — which is exactly where the collision
        // this fixes used to happen.
        fs::write(
            root.join("src/collide.py"),
            "class Foo:\n    def m(self):\n        return 1\n\ndef m():\n    return 2\n",
        )
        .expect("write source");

        let map = RepositoryMap::build(&root).expect("build repository map");

        let named_m: Vec<&FunctionNode> = map.functions.iter().filter(|f| f.name == "m").collect();
        assert_eq!(
            named_m.len(),
            2,
            "both `m` definitions must survive the projection"
        );
        assert_ne!(
            named_m[0].id, named_m[1].id,
            "same-named symbols in one file must not share a node id"
        );
        assert_ne!(
            named_m[0].line, named_m[1].line,
            "the fixtures are on different lines, which is what separates them"
        );

        // The property that actually matters: no two projected nodes
        // anywhere in the map may share an id.
        let mut seen = std::collections::HashSet::new();
        for node in map.graph.nodes.iter() {
            assert!(
                seen.insert(node.id.clone()),
                "duplicate node id {} in the projected graph",
                node.id
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    /// A `struct` and a `trait` sharing a name in one file must not
    /// collapse, which the kind-less id scheme could not distinguish.
    #[test]
    fn same_named_type_kinds_in_one_file_get_distinct_ids() {
        let root = std::env::temp_dir().join("aethyme_engine_kind_collision_test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).expect("create temp repo");
        fs::write(
            root.join("src/kinds.rs"),
            "pub struct Thing;\npub trait Thing { fn go(&self); }\n",
        )
        .expect("write rust source");

        let map = RepositoryMap::build(&root).expect("build repository map");

        let things: Vec<&ClassNode> = map.classes.iter().filter(|c| c.name == "Thing").collect();
        assert_eq!(things.len(), 2, "both `Thing` declarations must survive");
        assert_ne!(
            things[0].id, things[1].id,
            "a struct and a trait sharing a name must not share a node id"
        );
        assert_ne!(
            things[0].signature, things[1].signature,
            "the projections keep their distinct kinds"
        );

        let _ = fs::remove_dir_all(&root);
    }
}
