//! Ranking and signals over a map with a layout chosen by the test.

use std::fs;

use super::*;
use crate::graph::anchors::{resolve_anchors, resolve_anchors_redb};
use crate::graph::navigation::{graph_overview_view, graph_overview_view_redb};
use crate::graph::overview::{build_repo_overview, repo_overview_seed};
use crate::graph::signals::{evaluate_graph_signals, evaluate_graph_signals_redb};
use crate::model::task::TaskInput;
use crate::store::redb::graph_store::{GraphStore, ReadOnlyGraphStore};

const REPO: &str = "demo";

struct Layout {
    _dir: tempfile::TempDir,
    map: RepositoryMap,
    store: ReadOnlyGraphStore,
}

fn area_id(area: &str) -> String {
    format!("area:{REPO}:{area}")
}

/// The longest of the listed areas that holds `path`.
fn area_of(path: &str) -> Option<String> {
    ["app/core", "app/ui", "app", "lib", ".hidden", "refs"]
        .into_iter()
        .find(|area| path.starts_with(&format!("{area}/")))
        .map(area_id)
}

fn file(path: &str, role: FileRole) -> FileNode {
    FileNode::new(REPO, path, None, role, 10, 100, false, area_of(path))
}

fn function(path: &str, name: &str) -> FunctionNode {
    FunctionNode::new(
        REPO,
        format!("file:{REPO}:{path}").into(),
        path.into(),
        area_of(path).map(InternedStr::from),
        None,
        "python".into(),
        name.into(),
        1,
        format!("def {name}()").into(),
    )
}

fn class(path: &str, name: &str) -> ClassNode {
    ClassNode::new(
        REPO,
        format!("file:{REPO}:{path}").into(),
        path.into(),
        area_of(path).map(InternedStr::from),
        "python".into(),
        name.into(),
        1,
        format!("class {name}").into(),
    )
}

const SOURCES: &[&str] = &[
    "app/core/main.py",
    "app/core/util.py",
    "app/ui/view.ts",
    "lib/helper.rs",
    "lib/script.gd",
    "refs/tool.js",
];

const CONFIGS: &[(&str, &str)] = &[
    ("app/Cargo.toml", "manifest"),
    ("app/package.json", "json"),
    ("app/project.godot", "project"),
    ("app/core/settings.yaml", "yaml"),
    ("app/ui/runtime.env", "runtime"),
    ("app/other.config", "config"),
    ("app/more.toml", "toml"),
    ("app/data.json", "json"),
    ("app/autosave/state.toml", "toml"),
    ("app/notes.ini", "ini"),
    ("lib/Cargo.toml", "manifest"),
    ("Cargo.toml", "manifest"),
];

fn layout() -> Layout {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("seed.py"), "def seed():\n    return 1\n").unwrap();
    let (mut map, _) = RepositoryMap::build_from_fragments(dir.path()).unwrap();
    map.snapshot.root = format!("/{REPO}");
    map.snapshot.readme_path = Some("README.md".into());
    map.directories.clear();
    map.surfaces.clear();
    map.unresolved.clear();
    map.symbols.clear();
    map.areas = [
        ("app", false),
        ("lib", false),
        ("refs", false),
        (".hidden", false),
        ("app/core", true),
        ("app/ui", true),
    ]
    .into_iter()
    .map(|(prefix, inferred)| AreaNode::new(REPO, prefix, inferred))
    .collect();
    map.files = SOURCES
        .iter()
        .map(|path| file(path, FileRole::Source))
        .chain(CONFIGS.iter().map(|(path, _)| file(path, FileRole::Config)))
        .chain(
            [
                "README.md",
                "app/README.md",
                "lib/ARCHITECTURE.md",
                "refs/guide.md",
            ]
            .map(|path| file(path, FileRole::Doc)),
        )
        .chain([
            file("app/core/test_main.py", FileRole::Test),
            file("app/core/blob.bin", FileRole::Unknown),
            file("app/core/gen.py", FileRole::Generated),
        ])
        .collect();
    map.functions = vec![
        function("app/core/main.py", "main"),
        function("app/core/util.py", "load"),
        function("app/ui/view.ts", "render"),
        function("lib/helper.rs", "assist"),
        function("refs/tool.js", "tool"),
    ];
    map.classes = vec![class("app/core/util.py", "Loader")];
    let doc = |path: &str, kind: &str| {
        DocNode::new(
            REPO,
            &format!("file:{REPO}:{path}"),
            path,
            path,
            kind,
            area_of(path),
        )
    };
    map.docs = vec![
        doc("README.md", "readme"),
        doc("app/README.md", "readme"),
        doc("lib/ARCHITECTURE.md", "architecture"),
        doc("refs/guide.md", "guide"),
    ];
    map.configs = CONFIGS
        .iter()
        .map(|(path, kind)| {
            let file_id = format!("file:{REPO}:{path}");
            ConfigNode::new(REPO, &file_id, path, kind, area_of(path))
        })
        .collect();

    let file_id = |path: &str| format!("file:{REPO}:{path}");
    let config = |path: &str| format!("config:{REPO}:{path}");
    let id = |index: usize| map.functions[index].id.to_string();
    let loader = map.classes[0].id.to_string();
    let readme = map.docs[0].id.clone();
    let edges = [
        (
            config("app/Cargo.toml"),
            file_id("app/core/main.py"),
            EdgeKind::EntrypointFor,
            950,
        ),
        (
            config("app/Cargo.toml"),
            file_id("app/core/util.py"),
            EdgeKind::EntrypointFor,
            950,
        ),
        (
            config("app/package.json"),
            file_id("app/ui/view.ts"),
            EdgeKind::EntrypointFor,
            500,
        ),
        (
            config("lib/Cargo.toml"),
            file_id("lib/helper.rs"),
            EdgeKind::EntrypointFor,
            900,
        ),
        (
            config("app/project.godot"),
            area_id("app"),
            EdgeKind::EntrypointFor,
            800,
        ),
        (
            config("Cargo.toml"),
            file_id("app/core/main.py"),
            EdgeKind::EntrypointFor,
            990,
        ),
        (
            config("app/core/settings.yaml"),
            id(1),
            EdgeKind::Configures,
            900,
        ),
        (
            config("app/core/settings.yaml"),
            loader.clone(),
            EdgeKind::Configures,
            900,
        ),
        (
            config("app/ui/runtime.env"),
            area_id("app/ui"),
            EdgeKind::Configures,
            900,
        ),
        (
            config("app/Cargo.toml"),
            area_id("app"),
            EdgeKind::Configures,
            900,
        ),
        (id(0), id(1), EdgeKind::Calls, 900),
        (id(1), id(3), EdgeKind::Calls, 900),
        (id(2), id(3), EdgeKind::Calls, 700),
        (id(4), id(0), EdgeKind::References, 600),
        (id(0), loader, EdgeKind::References, 600),
        (
            file_id("app/core/main.py"),
            file_id("lib/helper.rs"),
            EdgeKind::Imports,
            900,
        ),
        (readme, id(0), EdgeKind::Documents, 800),
    ];
    map.edges = edges
        .into_iter()
        .map(|(from, to, kind, confidence)| Edge::new(from, to, kind, confidence, "test"))
        .collect();
    map.edges.sort();
    map.risk_flags = vec![RiskFlag::new(
        "app/core",
        RiskArea::Auth,
        RiskLevel::High,
        "credentials",
    )];
    map.graph = graph_build::build_graph_with_profile(&map).0;
    crate::index_store::materialize_graph_store(dir.path(), &map, "commit").unwrap();
    let store = GraphStore::open_read_only(dir.path()).unwrap();
    Layout {
        _dir: dir,
        map,
        store,
    }
}

#[test]
fn the_overview_ranks_entrypoints_and_configs_of_the_code_areas() {
    let layout = layout();
    let seed = repo_overview_seed(&layout.map);
    assert_eq!(
        &seed[..2],
        ["README.md", "app/README.md"],
        "documents lead the seed"
    );
    assert!(seed.contains(&"app/core/main.py".to_string()), "{seed:?}");
    let overview = build_repo_overview(&layout.map, &seed);
    assert_eq!(
        overview.overview_docs,
        ["README.md", "app/README.md", "lib/ARCHITECTURE.md"]
    );
    assert!(
        overview.code_areas.contains(&"app".to_string()),
        "{overview:?}"
    );
    assert!(!overview.code_areas.iter().any(|area| area.starts_with('.')));
    // Highest confidence first.
    assert_eq!(overview.entrypoints[0], "app/core/main.py");
    assert_eq!(overview.key_configs[0], "app/Cargo.toml", "{overview:?}");
    for skipped in ["app/autosave/state.toml", "app/notes.ini", "app/data.json"] {
        assert!(!overview.key_configs.contains(&skipped.to_string()));
    }
    for subarea in &overview.subareas {
        assert!(subarea.starts_with("app/"), "{subarea}");
    }
    // With nothing to steer by, only documented areas are candidates.
    let unseeded = build_repo_overview(&layout.map, &[]);
    assert!(
        !unseeded.code_areas.contains(&"refs".to_string()) || !unseeded.overview_docs.is_empty()
    );

    let memory = graph_overview_view(&layout.map);
    let disk = graph_overview_view_redb(&layout.store).unwrap();
    for view in [&memory, &disk] {
        assert!(view.code_areas.contains(&"app".to_string()), "{view:?}");
        assert!(
            view.entrypoints.contains(&"app/core/main.py".to_string()),
            "{view:?}"
        );
        assert!(
            view.key_configs.contains(&"app/Cargo.toml".to_string()),
            "{view:?}"
        );
    }
}

#[test]
fn signals_count_the_entrypoints_and_crossings_of_the_layout() {
    let layout = layout();
    let memory = evaluate_graph_signals(&layout.map);
    let disk = evaluate_graph_signals_redb(&layout.store).unwrap();
    for signals in [&memory, &disk] {
        for signal in [
            &signals.boundary_clarity,
            &signals.entrypoint_clarity,
            &signals.config_hygiene,
            &signals.parser_visibility,
        ] {
            assert!(signal.score <= 100);
            assert!(!signal.evidence.is_empty());
        }
        assert!(
            signals
                .entrypoint_clarity
                .evidence
                .iter()
                .any(|line| line.starts_with("direct code entrypoint edges: ")
                    && !line.ends_with(" 0")),
            "{:?}",
            signals.entrypoint_clarity
        );
    }
}

#[test]
fn config_anchors_favour_the_manifest_that_owns_the_named_area() {
    let layout = layout();
    for (text, first) in [
        (
            "which manifest manages the main code entrypoint in the app area",
            "app/Cargo.toml",
        ),
        (
            "which project config owns the main code entrypoint in lib",
            "lib/Cargo.toml",
        ),
        (
            "which config owns the core settings",
            "app/core/settings.yaml",
        ),
    ] {
        let task = TaskInput::from_task_text(text);
        for anchors in [
            resolve_anchors(&layout.map, &task, 6),
            resolve_anchors_redb(&layout.store, &task, 6).unwrap(),
        ] {
            let configs: Vec<&str> = anchors
                .iter()
                .filter(|anchor| anchor.reason.contains("config anchor"))
                .filter_map(|anchor| anchor.file.as_deref())
                .collect();
            assert!(configs.contains(&first), "{text}: {anchors:?}");
        }
    }
}
