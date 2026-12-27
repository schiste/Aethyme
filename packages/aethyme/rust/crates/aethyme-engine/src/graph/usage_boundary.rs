use crate::graph::analyzers::confidence_summary;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

// Phase 5 decision: usage-boundary stays hybrid V2. redb owns bounded seed
// discovery (public symbols plus candidate source/docs/config files), while
// query-time source text owns caller and docs/config evidence strings.
// Persisting evidence spans in redb would require explicit freshness/
// invalidation semantics before it could be trusted for removal decisions.

use crate::graph::facts::classify_exposure;
use crate::model::analysis::{
    AnswerStatus, DeadCodeAnswer, DeadCodeCandidate, DeadCodeFactCounts, DeadCodeGraphCounts,
    DeadCodeObservability, DeadCodeQuery, DeadCodeSummary, EvidencePacket, ExposureKind,
    FunctionFact,
};
use crate::model::class::ClassNode;
use crate::model::edge::EdgeKind;
use crate::model::file::{FileNode, FileRole};
use crate::model::function::FunctionNode;
use crate::store::redb::graph_store::{NeighborDirection, ReadOnlyGraphStore, StoredNode};

mod answer;
mod boundary_paths;
mod budget;
mod call_sites;
mod candidate_paths;
mod classification;
mod config_scan;
mod evidence;
mod lexing;
mod normalize;
mod php;
mod redb_paths;
mod scan_paths;
mod scope_first;
mod scope_first_redb;
mod seed_plan;
mod source_scan;
mod symbols;
mod text;
mod top_level_call;
#[cfg(test)]
mod top_level_call_tests;
mod walk;
use answer::build_usage_boundary_answer;
use boundary_paths::{is_inside_boundary, path_is_under_roots, relative_paths_to_full, root_paths};
use call_sites::source_line_calls_symbol;
use candidate_paths::{collect_adjacency_candidate_paths, collect_root_candidate_paths};
use classification::{
    classify_usage_boundary_exposure, qualified_name_for_usage_boundary,
    rank_usage_boundary_scan_files, sort_usage_boundary_symbols,
};
use config_scan::{has_extension, matches_file_set, scan_docs_config_files};
use evidence::{ambiguity_for, confidence_for, rationale_for, symbol_name_counts};
use lexing::{identifier_tokens, is_ignored_symbol_name, strip_line_comment, update_brace_depth};
use normalize::{
    is_excluded_relative_path, normalize_relative_path, normalize_roots, relative_path,
};
use php::{
    is_exported_top_level_function, is_public_php_method, php_function_name, php_type_declaration,
};
use redb_paths::{
    parent_class_for_function, path_index_prefix, redb_nodes_under_path, redb_root_prefixes,
};
use scan_paths::{docs_config_scan_path, is_php_source_path, source_scan_path};
pub use scope_first::analyze_usage_boundary_scope_first;
pub use scope_first_redb::analyze_usage_boundary_scope_first_redb;
use seed_plan::collect_redb_usage_seed_plan;
use source_scan::scan_source_files;
use symbols::collect_scope_symbols;
use text::{compact_code, compact_snippet, dedupe, is_identifier_char};
use top_level_call::contains_top_level_call;
use walk::{class_kind, collect_files};

const SOURCE_EXTENSIONS: &[&str] = &["php"];
const DOC_EXTENSIONS: &[&str] = &["md", "markdown", "rst", "txt"];
const CONFIG_EXTENSIONS: &[&str] = &["json", "yaml", "yml", "toml", "ini", "xml"];
const DEFAULT_EXCLUDED_DIRS: &[&str] = &[
    ".git",
    ".aethyme",
    ".venv",
    "node_modules",
    "vendor",
    "target",
    "dist",
    "build",
    "tests",
    "test",
    "spec",
];

#[derive(Debug, Clone)]
struct ScopedSymbol {
    fact: FunctionFact,
    class_kind: Option<String>,
}

#[derive(Debug, Default, Clone)]
struct UsageEvidence {
    internal_callers: BTreeSet<String>,
    external_callers: BTreeSet<String>,
    docs_config_references: BTreeSet<String>,
}

#[derive(Debug, Default)]
struct ScanStats {
    source_files: usize,
    docs: usize,
    configs: usize,
}

#[derive(Debug)]
struct ScanBudget {
    started_at: Instant,
    max_duration: Option<Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScanZone {
    Internal,
    External,
}

#[derive(Debug, Default)]
struct UsageBoundarySeedPlan {
    symbols: Vec<ScopedSymbol>,
    internal_source_files: Vec<PathBuf>,
    external_source_files: Vec<PathBuf>,
    docs_config_files: Vec<PathBuf>,
    stats: ScanStats,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileSet {
    Source,
    DocsConfig,
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use crate::model::analysis::AnswerStatus;

    use super::analyze_usage_boundary_scope_first;

    fn temp_repo(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir().join(format!("aethyme_engine_{name}_{nonce}"))
    }

    #[test]
    fn usage_boundary_finds_used_ambiguous_and_unused_php_methods() {
        let root = temp_repo("usage_boundary_php_methods");
        fs::create_dir_all(root.join("includes/Watchlist")).expect("create scope");
        fs::create_dir_all(root.join("includes/Api")).expect("create external");
        fs::write(
            root.join("includes/Watchlist/Store.php"),
            "<?php\nclass Store {\n    public function externalUsed() {}\n    public function internalOnly() {}\n    public function unusedMethod() {}\n}\n",
        )
        .expect("write store");
        fs::write(
            root.join("includes/Watchlist/Manager.php"),
            "<?php\nclass Manager {\n    public function run($store) { $store->internalOnly(); }\n}\n",
        )
        .expect("write manager");
        fs::write(
            root.join("includes/Api/Controller.php"),
            "<?php\nclass Controller {\n    public function handle($store) { $store->externalUsed(); }\n}\n",
        )
        .expect("write controller");

        let answer = analyze_usage_boundary_scope_first(
            &root,
            "includes/Watchlist",
            &[],
            true,
            Some(5_000),
            4,
        )
        .expect("analyze");

        let unused = answer
            .candidates
            .iter()
            .find(|candidate| candidate.function.name == "unusedMethod")
            .expect("unused method");
        assert_eq!(unused.status, AnswerStatus::Unused);

        let internal = answer
            .candidates
            .iter()
            .find(|candidate| candidate.function.name == "internalOnly")
            .expect("internal only method");
        assert_eq!(internal.status, AnswerStatus::Ambiguous);
        assert!(
            internal
                .ambiguity
                .contains(&"exported_but_internal_only".to_string())
        );

        let used = answer
            .excluded
            .iter()
            .find(|candidate| candidate.function.name == "externalUsed")
            .expect("external used method");
        assert_eq!(used.status, AnswerStatus::Used);
        assert_eq!(answer.summary.total_candidates, 4);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn usage_boundary_ignores_tests_as_external_callers() {
        let root = temp_repo("usage_boundary_ignores_tests");
        fs::create_dir_all(root.join("includes/Watchlist")).expect("create scope");
        fs::create_dir_all(root.join("tests/phpunit")).expect("create tests");
        fs::write(
            root.join("includes/Watchlist/Store.php"),
            "<?php\nclass Store {\n    public function onlyUsedByTest() {}\n}\n",
        )
        .expect("write store");
        fs::write(
            root.join("tests/phpunit/StoreTest.php"),
            "<?php\n$store->onlyUsedByTest();\n",
        )
        .expect("write test");

        let answer = analyze_usage_boundary_scope_first(
            &root,
            "includes/Watchlist",
            &[],
            true,
            Some(5_000),
            4,
        )
        .expect("analyze");

        let candidate = answer
            .candidates
            .iter()
            .find(|candidate| candidate.function.name == "onlyUsedByTest")
            .expect("candidate");
        assert_eq!(candidate.status, AnswerStatus::Unused);
        assert!(answer.excluded.is_empty());

        let _ = fs::remove_dir_all(&root);
    }
}
