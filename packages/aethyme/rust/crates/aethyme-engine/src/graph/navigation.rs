use crate::context_pack::{Anchor, AnchorKind};
use crate::graph::anchors::{resolve_anchors, resolve_anchors_redb};
use crate::graph::guidance::{build_in_scope, build_out_of_scope, navigation_order};
use crate::graph::overview::{
    build_repo_overview, config_family_key, config_is_overview_eligible, config_weight,
    is_code_like_path, is_doc_like_path, overview_seed, repo_overview_seed,
};
use crate::graph::signals::{GraphSignals, evaluate_graph_signals, evaluate_graph_signals_redb};
use crate::map::RepositoryMap;
use crate::model::area::AreaNode;
use crate::model::edge::Edge;
use crate::model::edge::{EdgeKind, edge_kind_label};
use crate::model::file::FileRole;
use crate::model::risk::{RiskFlag, RiskLevel};
use crate::model::scope::{ScopeBoundary, ScopeItem, ScopeKind};
use crate::model::task::TaskInput;
use crate::store::redb::graph_store::{
    GraphRelation as RedbGraphRelation, GraphStoreError, NeighborDirection, NodeDisplay,
    OverviewV2, OverviewV2Limits, ReadOnlyGraphStore, RedbRelationItem, StoredNode, StoredNodeKind,
};

mod area_names_redb;
mod area_profile_redb;
mod area_score_redb;
mod attachments;
mod attachments_redb;
mod calls;
mod calls_redb;
mod change_neighbors;
mod change_next;
mod change_order;
mod change_relations;
mod change_scope;
mod change_symbols;
mod display;
mod graph_overview_redb;
mod graph_views;
mod hierarchy;
mod hierarchy_redb;
mod labels;
mod node;
mod node_redb;
mod overview_items_redb;
mod overview_order;
mod overview_paths_redb;
mod redb_labels;
mod relations;
mod relations_redb;
mod risk_strings;
mod risks;
mod scope_paths;
mod scope_redb;
mod task_scope_redb;
mod task_views;
mod task_views_redb;
pub(crate) use area_names_redb::file_for_redb_symbol;
use area_names_redb::{file_area_name_redb_nav, redb_area_display_name, redb_area_name_by_id};
use area_profile_redb::{area_profile_redb, config_score_redb};
use area_score_redb::{area_score_redb, select_top_redb_areas, subarea_score_redb};
pub use attachments::{configs_view, docs_view};
pub use attachments_redb::{configs_view_redb, docs_view_redb};
pub use calls::{callees_view, callers_view};
pub use calls_redb::{callees_view_redb, callers_view_redb};
use change_neighbors::{change_neighbor_displays, change_neighbor_displays_redb};
use change_next::{change_task_next_items, change_task_next_items_redb};
use change_order::{change_task_anchor_displays, change_task_order, change_task_order_redb};
use change_relations::{
    change_display_for_redb_relation_item, change_display_for_relation_item,
    direct_change_relations, direct_change_relations_redb,
};
use change_scope::{cap_change_scope, extend_change_scope, extend_change_scope_redb};
use change_symbols::{scoped_change_symbols, scoped_change_symbols_redb};
use display::{
    area_for_node, relation_item_for_display, relation_item_for_task_display_redb,
    resolved_target_id,
};
pub use graph_overview_redb::graph_overview_view_redb;
pub use graph_views::{graph_expand_view, graph_expand_view_redb, graph_overview_view};
pub use hierarchy::{children_view, parents_view};
pub use hierarchy_redb::{children_view_redb, parents_view_redb};
pub(crate) use labels::task_navigation_order_redb;
use labels::{area_name, graph_kind, task_navigation_order};
pub use node::node_view;
pub use node_redb::node_view_redb;
use overview_items_redb::{overview_navigation_items_redb, overview_view_limits, repo_name_redb};
use overview_order::{
    overview_item_for_path, overview_navigation_order, push_unique_overview_item,
    repo_navigation_seed_redb,
};
use overview_paths_redb::{
    area_id_for_overview_redb, overview_entrypoints_redb, overview_key_configs_redb,
};
use redb_labels::{redb_annotations, redb_area_name, redb_kind_label, redb_node_source_confidence};
use relations::{limited_items, relation_item, relation_strings, relation_view};
use relations_redb::{relation_item_for_display_redb, relation_view_redb, resolved_redb_target_id};
use risk_strings::{risk_matches_id, risk_string};
use risks::{risks_for_anchors, risks_for_redb_anchors, risks_for_redb_target, risks_for_target};
pub(crate) use scope_paths::anchor_files_redb;
use scope_paths::push_unique_scope_area;
use scope_redb::build_out_of_scope_redb;
pub(crate) use scope_redb::{build_in_scope_redb, primary_area_names_redb};
pub use task_scope_redb::task_scope_with_anchors_redb;
pub use task_views::{task_anchors_view, task_expand_view, task_next_view, task_scope_view};
pub use task_views_redb::{
    task_anchors_view_redb, task_expand_view_redb, task_next_view_redb, task_scope_view_redb,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphNodeView {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub path: Option<String>,
    pub language: Option<String>,
    pub source: String,
    pub confidence: u16,
    pub area: Option<String>,
    pub annotations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct GraphRelationItem {
    pub id: String,
    pub kind: String,
    pub display: String,
    pub relation: String,
    pub confidence: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphRelationView {
    pub target: String,
    pub relation: String,
    pub items: Vec<GraphRelationItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskAnchorsView {
    pub task: String,
    pub anchors: Vec<Anchor>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskScopeView {
    pub task: String,
    pub navigation_order: Vec<String>,
    pub in_scope_files: Vec<String>,
    pub in_scope_symbols: Vec<String>,
    pub in_scope_areas: Vec<String>,
    pub out_of_scope: Vec<String>,
    pub risks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskExpandView {
    pub node: String,
    pub dependencies: Vec<String>,
    pub impact: Vec<String>,
    pub docs: Vec<String>,
    pub configs: Vec<String>,
    pub risks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphExpandView {
    pub target: GraphNodeView,
    pub parents: Vec<GraphRelationItem>,
    pub children: Vec<GraphRelationItem>,
    pub callers: Vec<GraphRelationItem>,
    pub callees: Vec<GraphRelationItem>,
    pub docs: Vec<GraphRelationItem>,
    pub configs: Vec<GraphRelationItem>,
    pub risks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoOverviewView {
    pub repo: String,
    pub overview_docs: Vec<String>,
    pub code_areas: Vec<String>,
    pub reference_areas: Vec<String>,
    pub subareas: Vec<String>,
    pub entrypoints: Vec<String>,
    pub key_configs: Vec<String>,
    pub representative_code_files: Vec<String>,
    pub representative_docs: Vec<String>,
    pub signals: GraphSignals,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RedbAreaProfile {
    code_bearing: bool,
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{
        callers_view, children_view, docs_view, graph_expand_view, node_view, task_anchors_view,
        task_scope_view,
    };
    use crate::map::RepositoryMap;
    use crate::model::task::TaskInput;

    #[test]
    fn node_view_returns_function_metadata() {
        let root = std::env::temp_dir().join("aethyme_engine_navigation_test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src/auth")).expect("create temp repo");
        fs::write(root.join("README.md"), "# Demo\n").expect("write readme");
        fs::write(
            root.join("src/auth/service.py"),
            "def validate_token():\n    return True\n\ndef main():\n    return validate_token()\n",
        )
        .expect("write source file");
        fs::write(root.join("src/auth/architecture.md"), "# Auth\n").expect("write docs");

        let map = RepositoryMap::build(&root).expect("build repository map");
        let function = map
            .functions
            .iter()
            .find(|function| function.name == "validate_token")
            .expect("function present");
        let view = node_view(&map, &function.id).expect("node view");

        assert_eq!(view.kind, "function");
        assert_eq!(view.path.as_deref(), Some("src/auth/service.py"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn navigation_views_expose_children_docs_and_task_scope() {
        let root = std::env::temp_dir().join("aethyme_engine_navigation_scope_test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("GameEngine/src")).expect("create engine dir");
        fs::write(root.join("README.md"), "# Demo\n").expect("write readme");
        fs::write(
            root.join("GameEngine/technical-architecture.md"),
            "# Architecture\n",
        )
        .expect("write docs");
        fs::write(
            root.join("GameEngine/src/main.rs"),
            "fn helper() {}\nfn main() { helper(); }\n",
        )
        .expect("write entrypoint");
        fs::write(
            root.join("GameEngine/Cargo.toml"),
            "[package]\nname='demo'\n",
        )
        .expect("write manifest");

        let map = RepositoryMap::build(&root).expect("build repository map");
        let children = children_view(&map, "GameEngine");
        assert!(!children.items.is_empty());
        let docs = docs_view(&map, "GameEngine/src/main.rs");
        let task = TaskInput::from_task_text("Explain this repo");
        let anchors = task_anchors_view(&map, &task);
        let scope = task_scope_view(&map, &task);

        assert!(!anchors.anchors.is_empty());
        assert!(!scope.navigation_order.is_empty());
        assert!(docs.relation == "docs");

        let main = map
            .functions
            .iter()
            .find(|function| function.name == "main")
            .expect("main function");
        let callers = callers_view(&map, &main.id);
        assert!(callers.items.is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn graph_expand_view_exposes_compact_navigation_slice() {
        let root = std::env::temp_dir().join("aethyme_engine_navigation_expand_test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("GameEngine/src")).expect("create engine dir");
        fs::write(
            root.join("GameEngine/technical-architecture.md"),
            "# Architecture\n",
        )
        .expect("write docs");
        fs::write(
            root.join("GameEngine/src/main.rs"),
            "fn helper() {}\nfn main() { helper(); }\n",
        )
        .expect("write entrypoint");
        fs::write(
            root.join("GameEngine/Cargo.toml"),
            "[package]\nname='demo'\n",
        )
        .expect("write manifest");

        let map = RepositoryMap::build(&root).expect("build repository map");
        let view = graph_expand_view(&map, "GameEngine/Cargo.toml").expect("expand view");

        assert_eq!(view.target.kind, "config");
        assert!(!view.configs.is_empty() || !view.docs.is_empty() || !view.parents.is_empty());

        let _ = fs::remove_dir_all(&root);
    }
}
