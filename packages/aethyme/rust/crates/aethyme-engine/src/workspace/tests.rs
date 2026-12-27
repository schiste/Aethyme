//! Cross-repository graphs: shared dependencies, blast radius and their JSON.

use aethyme_graph_indexer::{IndexerContext, WalkOptions, index_repo_to_disk};
use aethyme_graph_storage::bootstrap_repo;

use super::*;

fn repo(parent: &std::path::Path, name: &str, file: &str) -> WorkspaceRepo {
    let root = parent.join(name);
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        "class Thing:\n    pass\n\ndef act():\n    return 1\n",
    )
    .unwrap();
    bootstrap_repo(&root, "test-engine").unwrap();
    let ctx = IndexerContext::new(name, root.clone(), "test-engine").unwrap();
    index_repo_to_disk(&ctx, &WalkOptions::default()).unwrap();
    WorkspaceRepo {
        root: root.to_string_lossy().into_owned(),
        name: name.to_string(),
        map: RepositoryMap::build(&root).unwrap(),
        external_deps: Vec::new(),
    }
}

fn dep(name: &str, dep_type: &str) -> ExternalDep {
    ExternalDep {
        name: name.into(),
        dep_type: dep_type.into(),
        source_config: "manifest".into(),
    }
}

fn edge(from: (&str, &str), to: (&str, &str), evidence: &str) -> CrossRepoEdge {
    CrossRepoEdge {
        from_repo: from.0.into(),
        from_id: from.1.into(),
        to_repo: to.0.into(),
        to_id: to.1.into(),
        kind: CrossEdgeKind::DependsOn,
        confidence: 1,
        evidence: evidence.into(),
    }
}

#[test]
fn a_dependency_is_shared_when_two_repositories_declare_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut repos: Vec<WorkspaceRepo> = ["c", "a", "b"]
        .iter()
        .map(|name| repo(dir.path(), name, "lib/x.py"))
        .collect();
    repos[0].external_deps = vec![dep("serde", "cargo"), dep("left", "npm")];
    repos[1].external_deps = vec![
        dep("serde", "cargo"),
        dep("twice", "pip"),
        dep("twice", "pip"),
    ];
    repos[2].external_deps = vec![dep("serde", "cargo"), dep("left", "pip")];

    let shared = detect_shared_dependencies(&repos);
    // Declaring one twice in one repository, or under another package manager,
    // does not share it.
    assert_eq!(
        shared,
        [SharedDependency {
            name: "serde".into(),
            repos: vec!["a".into(), "b".into(), "c".into()],
            dep_type: "cargo".into(),
        }]
    );
    let edges = shared_dependency_edges(&shared);
    let pairs: Vec<(&str, &str)> = edges
        .iter()
        .map(|edge| (edge.from_repo.as_str(), edge.to_repo.as_str()))
        .collect();
    assert_eq!(pairs, [("a", "b"), ("a", "c"), ("b", "c")]);
    assert!(edges.iter().all(|edge| {
        edge.kind == CrossEdgeKind::SharedDependency
            && edge.from_id == "dep:serde"
            && edge.to_id == "dep:serde"
            && edge.evidence == "shared cargo dependency: serde"
    }));
}

#[test]
fn blast_radius_follows_edges_of_the_file_and_its_symbols_both_ways() {
    let dir = tempfile::tempdir().unwrap();
    let source = repo(dir.path(), "source", "lib/core.py");
    let other = repo(dir.path(), "other", "app/use.py");
    let file = source.map.files[0].id.to_string();
    let function = source.map.functions[0].id.to_string();
    let class = source.map.classes[0].id.to_string();
    let user = other.map.files[0].id.to_string();
    let display = other.map.display_for(&user);
    let graph = WorkspaceGraph {
        repos: vec![source, other],
        cross_edges: vec![
            edge(("source", &file), ("other", &user), "by file"),
            edge(("source", &function), ("other", &user), "by file"),
            edge(("source", &class), ("gone", "file:gone:x"), "by class"),
            edge(
                ("source", "file:source:elsewhere"),
                ("other", &user),
                "unrelated",
            ),
            edge(("other", &user), ("source", &function), "calls in"),
            edge(("gone", "file:gone:y"), ("source", &file), "lost"),
            edge(
                ("other", &user),
                ("source", "file:source:elsewhere"),
                "unrelated",
            ),
        ],
        shared_dependencies: Vec::new(),
    };

    let items = cross_repo_blast_radius(&graph, "source", "lib/core.py");
    let found: Vec<(&str, &str, &str)> = items
        .iter()
        .map(|item| {
            (
                item.repo.as_str(),
                item.display.as_str(),
                item.reason.as_str(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            ("gone", "file:gone:x", "by class"),
            ("gone", "file:gone:y", "reverse: lost"),
            ("other", display.as_str(), "by file"),
            ("other", display.as_str(), "reverse: calls in"),
        ]
    );
    assert!(cross_repo_blast_radius(&graph, "source", "lib/absent.py").is_empty());
    assert!(cross_repo_blast_radius(&graph, "nobody", "lib/core.py").is_empty());

    let rendered: serde_json::Value =
        serde_json::from_str(&crate::json::blast_radius(&items)).unwrap();
    assert_eq!(rendered[1]["reason"], "reverse: lost");
    assert_eq!(rendered[1]["id"], "file:gone:y");
}

#[test]
fn workspace_json_counts_each_repository_and_names_each_edge_kind() {
    let dir = tempfile::tempdir().unwrap();
    let mut only = repo(dir.path(), "only", "lib/core.py");
    only.external_deps = vec![dep("serde", "cargo")];
    let kinds = [
        (CrossEdgeKind::DependsOn, "depends_on"),
        (CrossEdgeKind::SharedDependency, "shared_dependency"),
        (CrossEdgeKind::DirectReference, "direct_reference"),
    ];
    let graph = WorkspaceGraph {
        repos: vec![only],
        cross_edges: kinds
            .iter()
            .map(|(kind, _)| CrossRepoEdge {
                kind: kind.clone(),
                ..edge(("a", "x"), ("b", "y"), "quote \" here")
            })
            .collect(),
        shared_dependencies: vec![SharedDependency {
            name: "serde".into(),
            repos: vec!["a".into(), "b".into()],
            dep_type: "cargo".into(),
        }],
    };

    let value: serde_json::Value =
        serde_json::from_str(&crate::json::workspace_graph(&graph)).unwrap();
    assert_eq!(value["repos"][0]["name"], "only");
    assert_eq!(value["repos"][0]["files"], 1);
    assert_eq!(value["repos"][0]["classes"], 1);
    assert_eq!(value["repos"][0]["external_deps"], 1);
    for (index, (_, name)) in kinds.iter().enumerate() {
        assert_eq!(value["cross_edges"][index]["kind"], *name);
        assert_eq!(value["cross_edges"][index]["evidence"], "quote \" here");
    }
    assert_eq!(
        value["shared_dependencies"][0],
        serde_json::json!({"name": "serde", "repos": ["a", "b"], "dep_type": "cargo"})
    );
}

#[test]
fn whole_map_renderers_match_their_streaming_forms() {
    let dir = tempfile::tempdir().unwrap();
    let map = repo(dir.path(), "solo", "lib/core.py").map;
    let mut full = Vec::new();
    crate::json::write_repository_map(&mut full, &map).unwrap();
    assert_eq!(crate::json::repository_map(&map).into_bytes(), full);
    let mut structure = Vec::new();
    crate::json::write_inspect_structure(&mut structure, &map).unwrap();
    assert_eq!(crate::json::inspect_structure(&map).into_bytes(), structure);
    let value: serde_json::Value = serde_json::from_slice(&full).unwrap();
    assert_eq!(value["classes"].as_array().unwrap().len(), 1);
}
