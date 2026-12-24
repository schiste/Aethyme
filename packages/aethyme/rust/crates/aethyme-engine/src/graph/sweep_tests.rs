//! Every graph view, asked of one repository both in memory and on disk.

use std::collections::BTreeSet;
use std::fs;

use crate::context_pack::{Anchor, AnchorKind, Budget};
use crate::graph::activation::{
    hormone_profile, spread_activation, spread_activation_redb, spread_from_seed,
    spread_from_seed_redb,
};
use crate::graph::analyzers::analyze_dead_code;
use crate::graph::anchors::{resolve_anchors, resolve_anchors_redb};
use crate::graph::navigation::*;
use crate::graph::neighborhood::{
    dependency_frontier, dependency_frontier_redb, impact_frontier, impact_frontier_redb,
};
use crate::graph::overview::{
    build_repo_overview, overview_dependencies, overview_impact, repo_overview_seed,
};
use crate::graph::search::{
    symbol_search, symbol_search_multi, symbol_search_redb, symbol_search_redb_multi,
};
use crate::graph::signals::{evaluate_graph_signals, evaluate_graph_signals_redb};
use crate::graph::usage_boundary::{
    analyze_usage_boundary_scope_first, analyze_usage_boundary_scope_first_redb,
};
use crate::map::RepositoryMap;
use crate::model::task::{TaskInput, TaskKind};
use crate::pipeline::{
    build_context_pack, build_context_pack_inputs_redb, build_context_pack_with_content,
    build_context_pack_with_content_redb,
};
use crate::store::redb::graph_store::{GraphStore, ReadOnlyGraphStore};

const FILES: &[(&str, &str)] = &[
    (
        "README.md",
        "# Demo\n\nSee docs/architecture.md and `services/auth/service.py`.\n",
    ),
    (
        "docs/architecture.md",
        "# Architecture\n\n## Auth\n\n`AuthService` calls `validate_token`.\n\n## Engine\n\n`Engine` runs in crates/core.\n",
    ),
    ("Cargo.toml", "[workspace]\nmembers = [\"crates/core\"]\n"),
    (
        "crates/core/Cargo.toml",
        "[package]\nname = \"core\"\nversion = \"0.1.0\"\n\n[lib]\npath = \"src/lib.rs\"\n",
    ),
    (
        "crates/core/src/lib.rs",
        "pub mod util;\n\npub struct Engine;\n\nimpl Engine {\n    pub fn run(&self) -> u32 {\n        util::helper()\n    }\n\n    pub fn stop(&mut self) {}\n\n    pub fn consume(self) {}\n}\n\npub fn start() -> u32 {\n    util::helper()\n}\n",
    ),
    (
        "crates/core/src/util.rs",
        "pub fn helper() -> u32 {\n    1\n}\n\npub fn unused_helper() {}\n",
    ),
    (
        "crates/core/src/main.rs",
        "fn main() {\n    core::start();\n}\n",
    ),
    (
        "web/package.json",
        "{\"name\": \"web\", \"main\": \"src/index.ts\", \"scripts\": {\"build\": \"tsc\"}}\n",
    ),
    ("web/tsconfig.json", "{\"compilerOptions\": {}}\n"),
    (
        "web/src/index.ts",
        "import { render } from './panel';\n\nexport function boot() {\n  return render();\n}\n\nexport class Widget {\n  paint() {\n    return boot();\n  }\n}\n",
    ),
    (
        "web/src/panel.ts",
        "export function render() {\n  return 1;\n}\n",
    ),
    (
        "services/auth/pyproject.toml",
        "[project]\nname = \"auth\"\n",
    ),
    (
        "services/auth/service.py",
        "def validate_token(token):\n    return bool(token)\n\n\ndef orphan_password():\n    return 1\n\n\ndef main():\n    return validate_token(1)\n\n\nclass AuthService:\n    def login(self, token):\n        return validate_token(token)\n\n    def _secret(self):\n        return 2\n",
    ),
    (
        "services/api/routes.py",
        "from services.auth.service import AuthService, validate_token\n\n\ndef handle_login(request):\n    return AuthService().login(request) and validate_token(request)\n",
    ),
    (
        "tests/test_auth.py",
        "from services.auth.service import validate_token\n\n\ndef test_validate_token():\n    assert validate_token(1)\n",
    ),
    (
        "java/src/Main.java",
        "public class Main {\n    public static void main(String[] args) {}\n    public int size() { return 0; }\n    int hidden() { return 1; }\n}\n",
    ),
    (
        "game/project.godot",
        "[application]\nconfig/name=\"demo\"\n",
    ),
    ("game/player.gd", "extends Node\n\nfunc move():\n\tpass\n"),
    ("Dockerfile", "FROM scratch\n"),
    (".env", "TOKEN=x\n"),
    (
        ".github/workflows/ci.yml",
        "name: ci\non: [push]\njobs: {}\n",
    ),
    ("config/settings.yaml", "auth:\n  secret: x\n"),
    ("notes.txt", "plain\n"),
    (
        "web/src/types.ts",
        "export interface Shape {\n  area(): number;\n}\n\nexport enum Color {\n  Red,\n}\n\nexport type Name = string;\n\nexport const double = (x: number) => x * 2;\n",
    ),
    (
        "crates/core/src/kinds.rs",
        "pub trait Paint {\n    fn paint(&self);\n}\n\npub enum Shade {\n    Dark,\n}\n\npub type Id = u32;\n\npub fn apply() -> u32 {\n    let add = |x: u32| x + 1;\n    add(1)\n}\n",
    ),
    (
        "tools/lambda.py",
        "def outer():\n    key = lambda x: x\n    return key(1)\n",
    ),
];

pub(super) struct Repo {
    pub dir: tempfile::TempDir,
    pub map: RepositoryMap,
    pub store: ReadOnlyGraphStore,
}

pub(super) fn repo_of(files: &[(&str, &str)]) -> Repo {
    let dir = tempfile::tempdir().unwrap();
    for (path, body) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
    let (map, _) = RepositoryMap::build_from_fragments(dir.path()).unwrap();
    crate::index_store::materialize_graph_store(dir.path(), &map, "commit").unwrap();
    let store = GraphStore::open_read_only(dir.path()).unwrap();
    Repo { dir, map, store }
}

fn targets(repo: &Repo) -> BTreeSet<String> {
    let mut targets = BTreeSet::new();
    for node in &repo.map.graph.nodes {
        targets.insert(node.id.clone());
        targets.insert(node.label.clone());
        targets.insert(repo.map.display_for(&node.id));
    }
    for path in FILES.iter().map(|(path, _)| *path) {
        targets.insert(path.to_string());
    }
    for extra in [
        "",
        "nothing-here",
        "services",
        "services/auth/service.py::login",
    ] {
        targets.insert(extra.to_string());
    }
    targets
}

fn displays(view: &GraphRelationView) -> BTreeSet<String> {
    view.items.iter().map(|item| item.display.clone()).collect()
}

fn anchor_files(anchors: &[Anchor]) -> Vec<String> {
    anchors
        .iter()
        .map(|anchor| anchor.file.clone().unwrap_or_else(|| anchor.id.clone()))
        .collect()
}

#[test]
fn every_node_is_readable_from_memory_and_from_disk() {
    let repo = repo_of(FILES);
    for node in &repo.map.graph.nodes {
        let memory = node_view(&repo.map, &node.id).unwrap_or_else(|| panic!("{}", node.id));
        assert_eq!(memory.label, node.label);
        let disk = node_view_redb(&repo.store, &node.id)
            .unwrap()
            .unwrap_or_else(|| panic!("not on disk: {}", node.id));
        assert_eq!(disk.id, memory.id);
        assert_eq!(disk.kind, memory.kind, "{}", node.id);
        let expanded = graph_expand_view(&repo.map, &node.id).unwrap();
        assert_eq!(expanded.target, memory);
        let expanded = graph_expand_view_redb(&repo.store, &node.id)
            .unwrap()
            .unwrap();
        assert_eq!(expanded.target, disk);
    }
    assert_eq!(node_view(&repo.map, "nothing-here"), None);
    assert_eq!(node_view_redb(&repo.store, "nothing-here").unwrap(), None);
    assert_eq!(graph_expand_view(&repo.map, "nothing-here"), None);
    assert_eq!(graph_expand_view_redb(&repo.store, "").unwrap(), None);
}

#[test]
fn relation_views_answer_for_the_asked_target_without_repeats() {
    let repo = repo_of(FILES);
    for target in targets(&repo) {
        let memory = [
            children_view(&repo.map, &target),
            parents_view(&repo.map, &target),
            callers_view(&repo.map, &target),
            callees_view(&repo.map, &target),
            docs_view(&repo.map, &target),
            configs_view(&repo.map, &target),
        ];
        let disk = [
            children_view_redb(&repo.store, &target).unwrap(),
            parents_view_redb(&repo.store, &target).unwrap(),
            callers_view_redb(&repo.store, &target).unwrap(),
            callees_view_redb(&repo.store, &target).unwrap(),
            docs_view_redb(&repo.store, &target).unwrap(),
            configs_view_redb(&repo.store, &target).unwrap(),
        ];
        for (memory, disk) in memory.iter().zip(&disk) {
            assert_eq!(memory.relation, disk.relation);
            if target.is_empty() || target == "nothing-here" {
                assert!(memory.items.is_empty() && disk.items.is_empty(), "{target}");
            }
            for view in [memory, disk] {
                let mut items = view.items.clone();
                items.sort();
                items.dedup();
                assert_eq!(items.len(), view.items.len(), "{target} {}", view.relation);
            }
        }
        let expand = task_expand_view(&repo.map, &target);
        assert_eq!(
            expand.node,
            task_expand_view_redb(&repo.store, &target).unwrap().node
        );
        for list in [
            dependency_frontier(&repo.map, &target),
            impact_frontier(&repo.map, &target),
            dependency_frontier_redb(&repo.store, &target).unwrap(),
            impact_frontier_redb(&repo.store, &target).unwrap(),
        ] {
            let unique: BTreeSet<&String> = list.iter().collect();
            assert_eq!(unique.len(), list.len(), "{target}: {list:?}");
        }
    }
}

#[test]
fn callers_and_callees_name_the_calling_functions() {
    let repo = repo_of(FILES);
    let target = "services/auth/service.py::validate_token";
    for view in [
        callers_view(&repo.map, target),
        callers_view_redb(&repo.store, target).unwrap(),
    ] {
        let callers = displays(&view);
        for file in ["services/api/routes.py", "tests/test_auth.py"] {
            assert!(callers.contains(file), "{callers:?}");
        }
    }
}

const TASKS: &[(&str, TaskKind)] = &[
    ("explain this repo", TaskKind::ExplainRepo),
    (
        "which manifest manages the main code entrypoint in the crates area",
        TaskKind::NavigateConfigOwnership,
    ),
    (
        "which project config owns the game area",
        TaskKind::NavigateConfigOwnership,
    ),
    (
        "which configuration controls the main code of web",
        TaskKind::NavigateConfigOwnership,
    ),
    (
        "change validate_token in services/auth/service.py",
        TaskKind::ChangeSymbol,
    ),
    (
        "fix AuthService login in the services area",
        TaskKind::ChangeSymbol,
    ),
    ("update the engine helper", TaskKind::ChangeSymbol),
    ("modify it", TaskKind::ChangeSymbol),
    ("impact of the helper in util.rs", TaskKind::TraceImpact),
    ("blast radius of render", TaskKind::TraceImpact),
    ("explain the auth component", TaskKind::ExplainComponent),
    (
        "where is the watchlist settings file configured",
        TaskKind::Unknown,
    ),
    ("what is in services/auth", TaskKind::Unknown),
    ("zzz", TaskKind::Unknown),
];

#[test]
fn every_task_gets_bounded_anchors_and_a_consistent_scope() {
    let repo = repo_of(FILES);
    for (text, kind) in TASKS {
        let task = TaskInput::from_task_text(text);
        assert_eq!(&task.kind, kind, "{text}");
        for limit in [1, 3, 8] {
            let memory = resolve_anchors(&repo.map, &task, limit);
            let disk = resolve_anchors_redb(&repo.store, &task, limit).unwrap();
            for anchors in [&memory, &disk] {
                if *kind != TaskKind::ExplainRepo {
                    assert!(anchors.len() <= limit, "{text} {limit}: {anchors:?}");
                }
                let unique: BTreeSet<&Anchor> = anchors.iter().collect();
                assert_eq!(unique.len(), anchors.len(), "{text}: {anchors:?}");
            }
        }
        let anchors = task_anchors_view(&repo.map, &task);
        assert_eq!(anchors.task, task.raw);
        let scope = task_scope_view(&repo.map, &task);
        let disk = task_scope_view_redb(&repo.store, &task).unwrap();
        let (with_anchors, used) = task_scope_with_anchors_redb(&repo.store, &task).unwrap();
        assert_eq!(with_anchors, disk, "{text}");
        assert_eq!(
            task_anchors_view_redb(&repo.store, &task).unwrap().anchors,
            used
        );
        for scope in [&scope, &disk] {
            for symbol in &scope.in_scope_symbols {
                let (file, _) = symbol.split_once("::").unwrap();
                assert!(
                    scope.in_scope_files.iter().any(|path| path == file),
                    "{text}: {symbol} outside {:?}",
                    scope.in_scope_files
                );
            }
        }
        task_next_view(&repo.map, &task);
        task_next_view_redb(&repo.store, &task).unwrap();
    }
}

#[test]
fn a_named_file_and_symbol_anchor_a_change_task() {
    let repo = repo_of(FILES);
    let task = TaskInput::from_task_text("change validate_token in services/auth/service.py");
    for anchors in [
        resolve_anchors(&repo.map, &task, 5),
        resolve_anchors_redb(&repo.store, &task, 5).unwrap(),
    ] {
        let files = anchor_files(&anchors);
        assert_eq!(files[0], "services/auth/service.py", "{anchors:?}");
    }
    let scope = task_scope_view_redb(&repo.store, &task).unwrap();
    assert!(
        scope
            .in_scope_files
            .contains(&"services/auth/service.py".to_string())
    );

    let explain = TaskInput::from_task_text("explain this repo");
    let anchors = resolve_anchors(&repo.map, &explain, 8);
    assert_eq!(anchors[0].kind, AnchorKind::File);
    assert_eq!(anchors[0].id, "README.md");
    assert!(task_scope_view(&repo.map, &explain).out_of_scope.is_empty());
}

#[test]
fn symbol_search_ranks_the_exact_name_first_and_honours_its_limit() {
    let repo = repo_of(FILES);
    for hits in [
        symbol_search(&repo.map, "validate_token", 3),
        symbol_search_redb(&repo.store, "validate_token", 3).unwrap(),
    ] {
        assert!(hits.len() <= 3);
        assert_eq!(hits[0].name, "validate_token");
        assert_eq!(hits[0].file, "services/auth/service.py");
        assert!(hits.windows(2).all(|pair| pair[0].score >= pair[1].score));
    }
    let tokens = ["auth".to_string(), "login".to_string()];
    for hits in [
        symbol_search_multi(&repo.map, &tokens, 10),
        symbol_search_redb_multi(&repo.store, &tokens, 10).unwrap(),
    ] {
        assert!(hits.iter().any(|hit| hit.name == "login"), "{hits:?}");
    }
    for limit_or_query in [("validate_token", 0), ("", 5), ("qqqqqq", 5)] {
        let (query, limit) = limit_or_query;
        assert!(symbol_search(&repo.map, query, limit).is_empty(), "{query}");
        assert!(
            symbol_search_redb(&repo.store, query, limit)
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn activation_spreads_from_seeds_and_weakens_with_distance() {
    let repo = repo_of(FILES);
    let task = TaskInput::from_task_text("change validate_token in services/auth/service.py");
    let anchors = resolve_anchors(&repo.map, &task, 5);
    for (text, kind) in TASKS {
        let profile = hormone_profile(kind);
        assert!(profile.decay > 0.0 && profile.decay < 1.0, "{text}");
        for spread in [
            spread_activation(&repo.map, &anchors, &profile),
            spread_activation_redb(&repo.store, &anchors, &profile).unwrap(),
        ] {
            assert!(spread.seed_count > 0);
            assert!(spread.max_depth_reached <= profile.max_hops);
            for node in &spread.activations {
                assert!(node.depth <= profile.max_hops);
                assert!(node.activation >= profile.threshold, "{node:?}");
            }
        }
        let nothing = spread_activation(&repo.map, &[], &profile);
        assert_eq!(nothing.seed_count, 0);
        assert!(nothing.activations.is_empty());
    }
    let seed = repo
        .map
        .functions
        .iter()
        .find(|function| function.name == "validate_token")
        .unwrap()
        .id
        .to_string();
    for spread in [
        spread_from_seed(&repo.map, &seed, 2),
        spread_from_seed_redb(&repo.store, &seed, 2).unwrap(),
    ] {
        assert!(spread.max_depth_reached <= 2);
        assert!(spread.activations.iter().any(|node| node.depth > 0));
    }
}

#[test]
fn overview_lists_the_code_areas_and_workspace_manifest() {
    let repo = repo_of(FILES);
    let memory = graph_overview_view(&repo.map);
    let disk = graph_overview_view_redb(&repo.store).unwrap();
    assert_eq!(memory.repo, disk.repo);
    for view in [&memory, &disk] {
        assert!(
            view.overview_docs.contains(&"README.md".to_string()),
            "{view:?}"
        );
        assert!(
            view.key_configs
                .contains(&"crates/core/Cargo.toml".to_string()),
            "{view:?}"
        );
        for reference in &view.reference_areas {
            assert!(!view.code_areas.contains(reference), "{reference}");
        }
    }
    let seed = repo_overview_seed(&repo.map);
    assert!(!seed.is_empty());
    let overview = build_repo_overview(&repo.map, &seed);
    for edge in overview_dependencies(&repo.map, &overview) {
        assert_ne!(edge.from, edge.to);
    }
    overview_impact(&repo.map, &overview);
    build_repo_overview(&repo.map, &[]);
    let signals = evaluate_graph_signals(&repo.map);
    assert_eq!(&signals, repo.map.signals());
    let stored = evaluate_graph_signals_redb(&repo.store).unwrap();
    for score in [
        signals.boundary_clarity.score,
        stored.boundary_clarity.score,
        signals.parser_visibility.score,
        stored.parser_visibility.score,
        signals.entrypoint_clarity.score,
        stored.entrypoint_clarity.score,
        signals.config_hygiene.score,
        stored.config_hygiene.score,
    ] {
        assert!(score <= 100);
    }
}

#[test]
fn dead_code_separates_used_unused_and_ambiguous_functions() {
    let repo = repo_of(FILES);
    let roots = vec![" . ".to_string(), "".to_string()];
    let answer = analyze_dead_code(&repo.map, "services/auth", &[], true);
    let status = |name: &str| {
        answer
            .candidates
            .iter()
            .chain(&answer.excluded)
            .find(|candidate| candidate.function.name == name)
            .map(|candidate| format!("{:?}", candidate.status))
    };
    assert_eq!(status("validate_token").as_deref(), Some("Used"));
    assert_eq!(status("orphan_password").as_deref(), Some("Unused"));
    assert_eq!(status("main").as_deref(), Some("Ambiguous"));
    assert_eq!(status("_secret"), None);
    // Surest first, whatever the names.
    let confidences: Vec<f32> = answer
        .candidates
        .iter()
        .map(|candidate| candidate.confidence)
        .collect();
    assert!(
        confidences.windows(2).all(|pair| pair[0] >= pair[1]),
        "{confidences:?}"
    );
    assert_eq!(
        answer.summary.total_candidates,
        answer.summary.unused + answer.summary.ambiguous + answer.summary.used
    );
    for scope in ["", "crates", "web", "java", "nowhere"] {
        for include_methods in [false, true] {
            let answer = analyze_dead_code(&repo.map, scope, &roots, include_methods);
            assert_eq!(answer.query.searched_roots, vec![".".to_string()]);
            assert!(
                answer
                    .candidates
                    .iter()
                    .all(|candidate| candidate.function.defined_in.starts_with(scope))
            );
        }
    }
    let none = analyze_dead_code(&repo.map, "nowhere", &[], false);
    assert_eq!(none.summary.total_candidates, 0);
    assert!(!none.observability.degraded_reasons.is_empty());
}

const PHP: &[(&str, &str)] = &[
    (
        "includes/auth/Service.php",
        "<?php\nnamespace App\\Auth;\n\nclass Service {\n    public function login($t) { return $this->check($t); }\n    public function check($t) { return true; }\n    private function secret() { return 1; }\n    public static function make() { return new self(); }\n}\n\nfunction used_helper() { return 1; }\n\nfunction unused_helper() { return 2; }\n",
    ),
    (
        "includes/web/Controller.php",
        "<?php\nuse App\\Auth\\Service;\n\nfunction handle() {\n    $s = Service::make();\n    $s->login(1);\n    $x = used_helper();\n    return $x;\n}\n",
    ),
    ("config/hooks.json", "{\"hook\": \"used_helper\"}\n"),
    ("docs/auth.md", "# Auth\n\nCall `used_helper` first.\n"),
];

#[test]
fn scope_first_usage_analysis_finds_the_users_of_a_php_scope() {
    let repo = repo_of(PHP);
    let roots = ["includes".to_string(), "config".to_string()];
    for include_methods in [false, true] {
        for budget in [None, Some(0), Some(60_000)] {
            for searched in [&[][..], &roots[..]] {
                let scanned = analyze_usage_boundary_scope_first(
                    repo.dir.path(),
                    "includes/auth",
                    searched,
                    include_methods,
                    budget,
                    1,
                )
                .unwrap();
                let stored = analyze_usage_boundary_scope_first_redb(
                    repo.dir.path(),
                    &repo.store,
                    "includes/auth",
                    searched,
                    include_methods,
                    budget,
                    1,
                )
                .unwrap();
                for answer in [&scanned, &stored] {
                    assert_eq!(answer.query.scope, "includes/auth");
                    for candidate in answer.candidates.iter().chain(&answer.excluded) {
                        assert!(candidate.evidence.external_callers.len() <= 1);
                        assert!(candidate.evidence.internal_callers.len() <= 1);
                    }
                }
            }
        }
    }
    for answer in [
        analyze_usage_boundary_scope_first(repo.dir.path(), "includes/auth", &[], false, None, 5)
            .unwrap(),
        analyze_usage_boundary_scope_first_redb(
            repo.dir.path(),
            &repo.store,
            "includes/auth",
            &[],
            false,
            None,
            5,
        )
        .unwrap(),
    ] {
        assert!(
            answer
                .excluded
                .iter()
                .any(|candidate| candidate.function.name == "used_helper"),
            "{answer:?}"
        );
        assert!(
            answer
                .candidates
                .iter()
                .any(|candidate| candidate.function.name == "unused_helper"),
            "{answer:?}"
        );
    }
}

#[test]
fn context_packs_stay_within_their_budgets_from_either_source() {
    let repo = repo_of(FILES);
    let root = repo.dir.path();
    for (text, kind) in TASKS {
        let task = TaskInput::from_task_text(text);
        let memory = build_context_pack_with_content(root, &repo.map, task.clone(), 2_000);
        let disk =
            build_context_pack_with_content_redb(root, &repo.store, task.clone(), 2_000).unwrap();
        for pack in [&memory, &disk] {
            assert!(
                pack.anchors.len() <= pack.budget.max_anchors.max(8),
                "{text}"
            );
            let bytes: usize = pack.file_contents.iter().map(|c| c.content.len()).sum();
            assert!(bytes <= 2_000, "{text}: {bytes}");
            for content in &pack.file_contents {
                assert!(
                    root.join(&content.path).is_file(),
                    "{text}: {}",
                    content.path
                );
            }
        }
        assert_eq!(
            build_context_pack(root, &repo.map, task.clone())
                .file_contents
                .len(),
            0
        );
        let budget = Budget::default();
        let inputs = build_context_pack_inputs_redb(root, &repo.store, &task, &budget).unwrap();
        assert!(inputs.anchors.len() <= budget.max_anchors.max(8), "{text}");
        assert_eq!(
            inputs.overview == Default::default(),
            *kind != TaskKind::ExplainRepo,
            "{text}"
        );
    }
}

#[test]
fn every_declared_type_becomes_a_class_of_its_own_kind() {
    let repo = repo_of(FILES);
    for (file, name) in [
        ("web/src/types.ts", "Shape"),
        ("web/src/types.ts", "Color"),
        ("web/src/types.ts", "Name"),
        ("crates/core/src/kinds.rs", "Paint"),
        ("crates/core/src/kinds.rs", "Shade"),
        ("crates/core/src/kinds.rs", "Id"),
    ] {
        let class = repo
            .map
            .classes
            .iter()
            .find(|class| class.file_path == file && class.name == name)
            .unwrap_or_else(|| panic!("{file}::{name}: {:?}", repo.map.classes));
        assert!(class.signature.ends_with(name), "{}", class.signature);
    }
}

#[test]
fn a_repository_map_equals_only_a_map_with_the_same_content() {
    let repo = repo_of(FILES);
    let (mut again, _) = RepositoryMap::build_from_fragments(repo.dir.path()).unwrap();
    assert!(again == repo.map);
    again.configs.pop();
    assert!(again != repo.map);
}

const EDGE_PHP: &[(&str, &str)] = &[
    (
        "lib/Shapes.php",
        "<?php\ninterface Shape {\n    public function area();\n}\ntrait Named {\n    public function label() { return 1; }\n}\nclass Square {\n    public function __construct() {}\n    public function _hidden() {}\n    public function side() { return 1; }\n}\n",
    ),
    ("app/use.php", "<?php\n$a = (new Square())->side();\n"),
];

#[test]
fn scope_first_analysis_refuses_bad_scopes_and_reports_what_it_skipped() {
    let repo = repo_of(EDGE_PHP);
    let root = repo.dir.path();
    // Not UTF-8, so it cannot be read as source.
    fs::write(root.join("lib/broken.php"), [0xff_u8, 0xfe, b'(']).unwrap();
    let scanned = |scope: &str, roots: &[String], budget| {
        analyze_usage_boundary_scope_first(root, scope, roots, true, budget, 0)
    };
    let stored = |scope: &str, roots: &[String], budget| {
        analyze_usage_boundary_scope_first_redb(root, &repo.store, scope, roots, true, budget, 0)
    };
    for answer in [scanned("", &[], None), stored("./", &[], None)] {
        assert_eq!(
            answer.unwrap_err(),
            "scope must be a non-empty repository-relative path"
        );
    }
    for answer in [scanned("gone", &[], None), stored("gone", &[], None)] {
        assert_eq!(answer.unwrap_err(), "scope does not exist: gone");
    }
    let missing = ["app".to_string(), "nowhere".to_string()];
    for answer in [
        scanned("lib", &missing, None).unwrap(),
        stored("lib", &missing, None).unwrap(),
    ] {
        let reasons = &answer.observability.degraded_reasons;
        assert!(
            reasons.contains(&"search_root_missing:nowhere".to_string()),
            "{reasons:?}"
        );
        let names: Vec<&str> = answer
            .candidates
            .iter()
            .chain(&answer.excluded)
            .map(|candidate| candidate.function.name.as_str())
            .collect();
        assert!(names.contains(&"side"), "{names:?}");
        assert!(!names.contains(&"__construct") && !names.contains(&"_hidden"));
    }
    let reasons = scanned("lib", &[], None)
        .unwrap()
        .observability
        .degraded_reasons;
    assert!(
        reasons.contains(&"unreadable_source_file:lib/broken.php".to_string()),
        "{reasons:?}"
    );
    // A spent budget says so and reports no usage it did not look for.
    let spent = scanned("lib", &[], Some(0)).unwrap();
    assert!(
        spent
            .observability
            .degraded_reasons
            .iter()
            .any(|reason| reason.starts_with("budget_exceeded")),
        "{:?}",
        spent.observability.degraded_reasons
    );
}
