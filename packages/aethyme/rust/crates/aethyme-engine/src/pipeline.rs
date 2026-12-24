use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::Path;

use crate::context_pack::{
    ActivationSummary, Anchor, AnchorKind, Budget, ContextPack, DependencyEdge, FileContent,
    ImpactItem, RepoOverview, Snippet,
};
use crate::graph::activation::{hormone_profile, spread_activation, spread_activation_redb};
use crate::graph::anchors::{resolve_anchors, resolve_anchors_redb};
use crate::graph::guidance::{build_in_scope, build_out_of_scope_activated, navigation_order};
use crate::graph::navigation::{
    anchor_files_redb, build_in_scope_redb, graph_overview_view_redb, primary_area_names_redb,
    task_navigation_order_redb,
};
use crate::graph::neighborhood::{
    dependency_frontier, dependency_frontier_redb, display_for_redb_id, impact_frontier,
    impact_frontier_redb, matching_target_ids_redb,
};
use crate::graph::overview::{
    build_repo_overview, overview_dependencies, overview_impact, repo_overview_seed,
};
use crate::graph::signals::{evaluate_graph_signals, evaluate_graph_signals_redb};
use crate::map::RepositoryMap;
use crate::model::edge::EdgeKind;
use crate::model::risk::{RiskFlag, RiskLevel};
use crate::model::scope::ScopeBoundary;
use crate::model::task::TaskInput;
use crate::snippets::{select_snippets, select_snippets_redb};
use crate::store::redb::graph_store::{
    GraphStoreError, NeighborDirection, OverviewV2, OverviewV2Limits, ReadOnlyGraphStore,
};

mod build_redb;
#[cfg(test)]
mod content_tests;
mod contents;
mod focused;
mod focused_redb;
mod from_map;
mod inputs;
mod overview_redb;
mod primary_areas;
mod scope_redb;
pub use build_redb::{
    build_context_pack_inputs_redb, build_context_pack_redb, build_context_pack_with_content_redb,
};
use contents::read_file_contents;
use focused::{focused_dependencies, focused_impact};
use focused_redb::{focused_dependencies_redb, focused_impact_redb};
pub use from_map::{build_context_pack, build_context_pack_with_content};
use overview_redb::{
    overview_dependencies_redb, overview_impact_redb, overview_v2_all_redb, pack_summary_redb,
};
use primary_areas::{display_in_primary_area, primary_area_names};
use scope_redb::{
    build_out_of_scope_activated_redb, display_in_primary_area_redb, filtered_risk_flags_redb,
};

#[derive(Debug, Clone)]
pub struct ContextPackInputs {
    pub summary: crate::context_pack::PackSummary,
    pub signals: crate::graph::signals::GraphSignals,
    pub overview: RepoOverview,
    pub anchors: Vec<Anchor>,
    pub in_scope: ScopeBoundary,
    pub out_of_scope: ScopeBoundary,
    pub dependencies: Vec<DependencyEdge>,
    pub impact: Vec<ImpactItem>,
    pub snippets: Vec<Snippet>,
    pub risk_flags: Vec<RiskFlag>,
    pub navigation_order: Vec<String>,
    pub activation_summary: Option<ActivationSummary>,
}

use crate::model::edge::edge_kind_label;

#[cfg(test)]
mod tests {
    use std::fs;

    use super::build_context_pack;
    use crate::map::RepositoryMap;
    use crate::model::task::TaskInput;

    #[test]
    fn explain_repo_pack_includes_readme_anchor() {
        let root = std::env::temp_dir().join("aethyme_engine_pack_test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).expect("create temp repo");
        fs::write(root.join("README.md"), "# Demo\n").expect("write readme");
        fs::write(root.join("src/main.py"), "def main():\n    return 1\n")
            .expect("write entrypoint");

        let map = RepositoryMap::build(&root).expect("build map");
        let pack = build_context_pack(&root, &map, TaskInput::from_task_text("Explain this repo"));

        assert!(!pack.anchors.is_empty());
        assert!(
            pack.navigation_order
                .iter()
                .any(|value| value == "README.md")
        );
        assert!(pack.navigation_order.iter().any(|value| value == "src"));
        assert!(pack.out_of_scope.areas.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn change_symbol_pack_uses_anchor_file_for_dependency_frontier() {
        let root = std::env::temp_dir().join("aethyme_engine_change_symbol_pack_test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).expect("create temp repo");
        fs::write(
            root.join("src/main.py"),
            "from auth import validate_token\n\n".to_string()
                + "def main():\n    return validate_token()\n",
        )
        .expect("write entrypoint");
        fs::write(
            root.join("src/auth.py"),
            "def validate_token():\n    return True\n",
        )
        .expect("write source file");

        let map = RepositoryMap::build(&root).expect("build map");
        let pack = build_context_pack(
            &root,
            &map,
            TaskInput::from_task_text("Update validate_token flow"),
        );

        assert!(
            pack.anchors
                .iter()
                .any(|anchor| anchor.id.contains("validate_token"))
        );
        assert!(
            pack.in_scope
                .files
                .iter()
                .any(|item| item.value == "src/auth.py")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn config_navigation_pack_stays_area_bounded() {
        let root = std::env::temp_dir().join("aethyme_engine_config_nav_pack_test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("GameEngine/src")).expect("create engine dir");
        fs::create_dir_all(root.join("Other")).expect("create other dir");
        fs::write(root.join("GameEngine/src/lib.rs"), "pub fn main() {}\n")
            .expect("write entrypoint");
        fs::write(
            root.join("GameEngine/Cargo.toml"),
            "[package]\nname='demo'\n",
        )
        .expect("write manifest");
        fs::write(root.join("Other/project.godot"), "[application]\n")
            .expect("write unrelated config");

        let map = RepositoryMap::build(&root).expect("build map");
        let pack = build_context_pack(
            &root,
            &map,
            TaskInput::from_task_text(
                "Find the manifest that manages the main code entrypoint in the GameEngine area",
            ),
        );

        assert!(
            pack.in_scope
                .areas
                .iter()
                .any(|item| item.value == "GameEngine")
        );
        assert!(
            pack.in_scope
                .files
                .iter()
                .all(|item| item.value.starts_with("GameEngine/"))
        );
        assert!(
            pack.dependencies
                .iter()
                .all(|edge| edge.to.starts_with("GameEngine") || edge.to == "GameEngine")
        );
        assert!(
            pack.impact
                .iter()
                .all(|item| item.file.starts_with("GameEngine") || item.file == "GameEngine")
        );

        let _ = fs::remove_dir_all(&root);
    }
}
