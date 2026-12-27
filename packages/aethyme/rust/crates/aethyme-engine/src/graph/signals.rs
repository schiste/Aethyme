use std::collections::{BTreeMap, BTreeSet};

use crate::map::RepositoryMap;
use crate::model::area::AreaNode;
use crate::model::class::ClassNode;
use crate::model::config::ConfigNode;
use crate::model::edge::Edge;
use crate::model::edge::EdgeKind;
use crate::model::file::{FileNode, FileRole};
use crate::model::function::FunctionNode;
use crate::store::redb::graph_store::{GraphStoreError, OverviewV2Limits, ReadOnlyGraphStore};

mod boundary;
mod config_files;
mod context;
mod coupling;
mod edge_kinds;
mod entrypoints;
mod evaluate;
mod hygiene;
mod levels;
mod parsers;
mod paths;
use boundary::{boundary_clarity, boundary_clarity_redb};
use config_files::{config_family_key, is_operational_config};
use coupling::{hidden_coupling, hidden_coupling_redb};
use edge_kinds::{is_signal_coupling_edge, is_signal_extraction_edge, is_signal_semantic_edge};
use entrypoints::{entrypoint_clarity, entrypoint_clarity_redb};
pub use evaluate::{evaluate_graph_signals, evaluate_graph_signals_redb};
use hygiene::{config_hygiene, config_hygiene_redb};
use levels::{clamp_score, ratio_scaled, signal_level};
use parsers::{parser_visibility, parser_visibility_redb};
use paths::{config_path, is_code_path, is_generic_name, is_supported_language};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalAssessment {
    pub score: u16,
    pub level: String,
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphSignals {
    pub boundary_clarity: SignalAssessment,
    pub entrypoint_clarity: SignalAssessment,
    pub config_hygiene: SignalAssessment,
    pub hidden_coupling: SignalAssessment,
    pub parser_visibility: SignalAssessment,
}

struct RedbSignalContext {
    files: Vec<FileNode>,
    areas: Vec<AreaNode>,
    functions: Vec<FunctionNode>,
    classes: Vec<ClassNode>,
    configs: Vec<ConfigNode>,
    edges: Vec<Edge>,
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::map::RepositoryMap;

    use super::evaluate_graph_signals;

    #[test]
    fn evaluate_graph_signals_returns_all_metrics() {
        let root = std::env::temp_dir().join("aethyme_engine_signals_test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src/core")).expect("create repo");
        fs::write(root.join("README.md"), "# Demo\n").expect("write readme");
        fs::write(root.join("Cargo.toml"), "[package]\nname='demo'\n").expect("write cargo");
        fs::write(
            root.join("src/core/main.py"),
            "def main():\n    return helper()\n\ndef helper():\n    return 1\n",
        )
        .expect("write source");

        let map = RepositoryMap::build(&root).expect("build map");
        let signals = evaluate_graph_signals(&map);

        assert!(signals.boundary_clarity.score <= 100);
        assert!(!signals.entrypoint_clarity.evidence.is_empty());
        assert!(!signals.config_hygiene.evidence.is_empty());
        assert!(!signals.hidden_coupling.evidence.is_empty());
        assert!(!signals.parser_visibility.evidence.is_empty());
    }
}
