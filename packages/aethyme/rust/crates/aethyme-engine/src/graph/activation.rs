use std::collections::{HashMap, VecDeque};

use crate::context_pack::Anchor;
use crate::graph::neighborhood::matching_target_ids_redb;
use crate::map::RepositoryMap;
use crate::model::edge::EdgeKind;
use crate::model::task::TaskKind;
use crate::store::redb::graph_store::{
    GraphRelation, GraphStoreError, NeighborDirection, ReadOnlyGraphStore,
};

mod adjacency;
mod profile;
mod propagate_redb;
mod results;
mod spread;
mod spread_redb;
use profile::edge_kind_index;
pub use profile::hormone_profile;
use propagate_redb::spread_activation_ids_redb;
pub use spread::{spread_activation, spread_from_seed};
pub use spread_redb::{spread_activation_redb, spread_from_seed_redb};

const EDGE_KIND_COUNT: usize = 9;

pub struct HormoneProfile {
    pub weights: [f64; EDGE_KIND_COUNT],
    pub decay: f64,
    pub threshold: f64,
    pub max_hops: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NodeActivation {
    pub id: String,
    pub activation: f64,
    pub depth: usize,
    pub source_seed: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActivationMap {
    pub activations: Vec<NodeActivation>,
    pub seed_count: usize,
    pub total_nodes_visited: usize,
    pub max_depth_reached: usize,
}

struct AdjacencyIndex {
    outgoing: HashMap<String, Vec<(String, EdgeKind)>>,
    incoming: HashMap<String, Vec<(String, EdgeKind)>>,
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::map::RepositoryMap;
    use crate::model::task::TaskInput;

    fn test_repo(suffix: &str) -> (std::path::PathBuf, RepositoryMap) {
        let root = std::env::temp_dir().join(format!("aethyme_activation_{suffix}"));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("GameEngine/src")).expect("create engine dir");
        fs::create_dir_all(root.join("Other")).expect("create other dir");
        fs::write(
            root.join("GameEngine/src/lib.rs"),
            "pub fn main() {}\npub fn helper() {}\n",
        )
        .expect("write entrypoint");
        fs::write(
            root.join("GameEngine/Cargo.toml"),
            "[package]\nname='demo'\n",
        )
        .expect("write manifest");
        fs::write(root.join("Other/project.godot"), "[application]\n").expect("write config");
        fs::write(root.join("README.md"), "# Demo\n").expect("write readme");

        let map = RepositoryMap::build(&root).expect("build map");
        (root, map)
    }

    #[test]
    fn seeds_have_activation_one() {
        let (root, map) = test_repo("seeds");
        let task = TaskInput::from_task_text(
            "Find the manifest that manages the main code entrypoint in the GameEngine area",
        );
        let anchors = crate::graph::anchors::resolve_anchors(&map, &task, 3);
        let profile = hormone_profile(&task.kind);
        let activation = spread_activation(&map, &anchors, &profile);

        // After matching_target_ids resolution, seeds are graph node IDs.
        // All seed nodes (depth 0) should have activation 1.0.
        let seed_nodes: Vec<&NodeActivation> = activation
            .activations
            .iter()
            .filter(|n| n.depth == 0)
            .collect();
        assert!(!seed_nodes.is_empty(), "should have at least one seed node");
        for node in &seed_nodes {
            assert!(
                (node.activation - 1.0).abs() < f64::EPSILON,
                "seed {} should have activation 1.0, got {}",
                node.id,
                node.activation
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn activation_decays_with_distance() {
        let (root, map) = test_repo("decays");
        let task = TaskInput::from_task_text(
            "Find the manifest that manages the main code entrypoint in the GameEngine area",
        );
        let anchors = crate::graph::anchors::resolve_anchors(&map, &task, 3);
        let profile = hormone_profile(&task.kind);
        let activation = spread_activation(&map, &anchors, &profile);

        // Non-seed nodes (depth > 0) should have activation < 1.0
        let non_seed_nodes: Vec<&NodeActivation> = activation
            .activations
            .iter()
            .filter(|n| n.depth > 0)
            .collect();

        for node in &non_seed_nodes {
            assert!(
                node.activation < 1.0,
                "non-seed {} should have activation < 1.0, got {}",
                node.id,
                node.activation
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn threshold_cutoff_limits_propagation() {
        let (root, map) = test_repo("threshold");
        let task = TaskInput::from_task_text("Explain this repo");
        let anchors = crate::graph::anchors::resolve_anchors(&map, &task, 5);
        let profile = hormone_profile(&task.kind);
        let activation = spread_activation(&map, &anchors, &profile);

        for node in &activation.activations {
            assert!(
                node.activation >= profile.threshold,
                "node {} has activation {} below threshold {}",
                node.id,
                node.activation,
                profile.threshold,
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn navigate_config_amplifies_configures_over_calls() {
        let profile = hormone_profile(&TaskKind::NavigateConfigOwnership);
        let configures_weight = profile.weights[edge_kind_index(&EdgeKind::Configures)];
        let calls_weight = profile.weights[edge_kind_index(&EdgeKind::Calls)];
        assert!(
            configures_weight > calls_weight,
            "NavigateConfig should amplify Configures ({}) over Calls ({})",
            configures_weight,
            calls_weight,
        );
    }

    #[test]
    fn spread_from_seed_returns_activation_map() {
        let (root, map) = test_repo("from_seed");
        let activation = spread_from_seed(&map, "GameEngine/Cargo.toml", 3);

        assert!(
            activation.seed_count >= 1,
            "should resolve at least one seed"
        );
        assert!(!activation.activations.is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn activated_set_filters_by_threshold() {
        let (root, map) = test_repo("activated_set");
        let task = TaskInput::from_task_text("Explain this repo");
        let anchors = crate::graph::anchors::resolve_anchors(&map, &task, 5);
        let profile = hormone_profile(&task.kind);
        let activation = spread_activation(&map, &anchors, &profile);

        let high_set = activation.activated_set(0.5);
        let low_set = activation.activated_set(0.1);

        assert!(
            high_set.len() <= low_set.len(),
            "higher threshold should yield fewer or equal nodes",
        );

        let _ = fs::remove_dir_all(&root);
    }
}
