//! A call through an imported name is linked to the function it names, and
//! Rust items of every kind become nodes.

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
    let context = IndexerContext::new("linked", temp.path(), "0.1.0").unwrap();
    index_repo_to_disk(&context, &WalkOptions::default()).unwrap();
    link_repo(&context).unwrap();
    temp
}

fn calls(root: &Path, file: &str, target: &str) -> bool {
    let id = read_fragment(root, "pkg/util.py")
        .unwrap()
        .nodes()
        .iter()
        .find(|node| node.name() == Some(target))
        .unwrap()
        .id()
        .clone();
    read_fragment(root, file)
        .unwrap()
        .edges()
        .iter()
        .any(|edge| edge.kind() == EdgeKind::Calls && edge.dst_id() == &id)
}

#[test]
fn calls_through_every_import_form_reach_the_function() {
    let temp = indexed(&[
        ("pkg/__init__.py", ""),
        ("pkg/util.py", "def helper():\n    pass\n"),
        (
            "dotted.py",
            "import pkg.util\n\ndef f():\n    pkg.util.helper()\n",
        ),
        (
            "aliased.py",
            "from pkg import util as u\n\ndef f():\n    u.helper()\n",
        ),
        (
            "named.py",
            "from pkg.util import helper\n\ndef f():\n    helper()\n",
        ),
        (
            "unrelated.py",
            "import pkg.util\n\ndef f():\n    pkg.other.helper()\n",
        ),
        (
            "shallow.py",
            "import pkg.util\n\ndef f():\n    pkg.helper()\n",
        ),
    ]);
    assert!(!calls(temp.path(), "shallow.py", "helper"));
    for file in ["dotted.py", "aliased.py", "named.py"] {
        assert!(calls(temp.path(), file, "helper"), "{file}");
    }
    assert!(!calls(temp.path(), "unrelated.py", "helper"));
}

#[test]
fn rust_items_of_every_kind_become_nodes() {
    let temp = indexed(&[(
        "src/lib.rs",
        "pub union Raw {\n    a: u32,\n}\npub struct Held;\npub enum Choice {\n    One,\n}\n\
         pub trait Run {\n    fn go(&self) {\n        helper();\n    }\n}\n\
         pub type Alias = Held;\nimpl Held {\n    fn make() {\n        helper();\n    }\n}\n\
         pub const LIMIT: u32 = 1;\npub static NAME: &str = \"x\";\n\
         use std::{fmt, io::Write as _};\nfn helper() {}\nmod nested {}\n",
    )]);
    let fragment = read_fragment(temp.path(), "src/lib.rs").unwrap();
    for (kind, name) in [
        (NodeKind::Struct, "Raw"),
        (NodeKind::Struct, "Held"),
        (NodeKind::Enum, "Choice"),
        (NodeKind::Trait, "Run"),
        (NodeKind::Method, "go"),
        (NodeKind::TypeAlias, "Alias"),
        (NodeKind::Function, "make"),
        (NodeKind::Function, "helper"),
        (NodeKind::GlobalVariable, "LIMIT"),
        (NodeKind::GlobalVariable, "NAME"),
    ] {
        assert!(
            fragment
                .nodes()
                .iter()
                .any(|node| node.kind() == kind && node.name() == Some(name)),
            "{kind:?} {name}"
        );
    }
}
