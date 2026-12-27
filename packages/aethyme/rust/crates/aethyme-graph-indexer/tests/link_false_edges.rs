//! The linker never invents an edge: an import that names something outside
//! the repository stays unresolved, and an import binds only to a module of
//! the importer's language.

use std::path::Path;

use aethyme_graph_indexer::{IndexerContext, WalkOptions, index_repo_to_disk, link_repo};
use aethyme_graph_schema::{EdgeKind, NodeKind};
use aethyme_graph_storage::read_fragment;

fn indexed(files: &[(&str, &str)]) -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    for (relative, contents) in files {
        let path = temp.path().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }
    let context = IndexerContext::new("edges", temp.path(), "0.1.0").unwrap();
    index_repo_to_disk(&context, &WalkOptions::default()).unwrap();
    link_repo(&context).unwrap();
    temp
}

/// Where each `kind` edge of `file` ends: `path` for a file node,
/// `path#name` for a symbol, `unresolved` for a placeholder.
fn targets(root: &Path, file: &str, kind: EdgeKind, candidates: &[(&str, &str)]) -> Vec<String> {
    let fragments: Vec<_> = candidates
        .iter()
        .map(|(path, _)| (*path, read_fragment(root, path).unwrap()))
        .collect();
    let fragment = read_fragment(root, file).unwrap();
    let mut found: Vec<String> = fragment
        .edges()
        .iter()
        .filter(|edge| edge.kind() == kind)
        .map(|edge| {
            fragments
                .iter()
                .flat_map(|(path, other)| other.nodes().iter().map(move |node| (path, node)))
                .find(|(_, node)| {
                    node.id() == edge.dst_id() && node.kind() != NodeKind::UnresolvedSymbol
                })
                .map_or_else(
                    || "unresolved".to_string(),
                    |(path, node)| match node.name() {
                        Some(name) => format!("{path}#{name}"),
                        None => (*path).to_string(),
                    },
                )
        })
        .collect();
    found.sort();
    found
}

#[test]
fn an_import_of_something_outside_the_repository_binds_to_nothing() {
    // Each repository has exactly one unrelated item with the imported name.
    let cases: [(&str, &[(&str, &str)]); 3] = [
        (
            "python",
            &[
                (
                    "cli.py",
                    "from requests import get\n\ndef main():\n    get()\n",
                ),
                (
                    "cache.py",
                    "class Cache:\n    def get(self):\n        pass\n",
                ),
            ],
        ),
        (
            "rust",
            &[
                ("src/lib.rs", "use serde::Serialize;\n"),
                ("src/wire.rs", "pub struct Serialize;\n"),
            ],
        ),
        (
            "php",
            &[
                ("app.php", "<?php\nuse Illuminate\\Support\\Str;\n"),
                ("text.php", "<?php\nclass Str {}\n"),
            ],
        ),
    ];
    let mut invented = Vec::new();
    for (language, files) in cases {
        let temp = indexed(files);
        for kind in [EdgeKind::Imports, EdgeKind::Calls] {
            for target in targets(temp.path(), files[0].0, kind, files) {
                if target != "unresolved" {
                    invented.push(format!("{language}: {kind:?} -> {target}"));
                }
            }
        }
    }
    assert!(invented.is_empty(), "invented edges: {invented:#?}");
}

#[test]
fn a_module_name_shared_across_languages_binds_within_the_importer_language() {
    let files = [
        ("cli.py", "import util\n\ndef main():\n    util.helper()\n"),
        ("util.py", "def helper():\n    pass\n"),
        ("util.ts", "export function helper() {}\n"),
    ];
    let temp = indexed(&files);
    assert_eq!(
        targets(temp.path(), "cli.py", EdgeKind::Imports, &files),
        ["util.py"]
    );
    assert_eq!(
        targets(temp.path(), "cli.py", EdgeKind::Calls, &files),
        ["util.py#helper"]
    );
}
