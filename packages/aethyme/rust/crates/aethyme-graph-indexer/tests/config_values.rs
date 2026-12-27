//! Configuration files become one node per scalar, named by its dotted path,
//! and a value naming a symbol references it.

use std::collections::BTreeSet;
use std::path::Path;

use aethyme_graph_indexer::{IndexerContext, WalkOptions, index_repo_to_disk};
use aethyme_graph_schema::{EdgeKind, NodeKind};
use aethyme_graph_storage::read_fragment;

fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

fn keys(root: &Path, file: &str) -> BTreeSet<String> {
    read_fragment(root, file)
        .unwrap()
        .nodes()
        .iter()
        .filter(|node| node.kind() == NodeKind::ConfigValue)
        .map(|node| node.name().unwrap().to_owned())
        .collect()
}

fn set(keys: &[&str]) -> BTreeSet<String> {
    keys.iter().map(|key| (*key).to_owned()).collect()
}

#[test]
fn scalars_are_read_from_json_yaml_and_toml() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write(
        root,
        "app.json",
        "{\n \"a\": {\"b\": \"x\"},\n \"list\": [\"y\", 2, [], [true]],\n \
         \"none\": {},\n \"esc\": \"q\\\" { } : ,\"\n}\n",
    );
    write(root, "bare.json", "\"only a string\"\n");
    write(root, "broken.json", "{\"a\": 1,}\n");
    write(
        root,
        "app.yaml",
        "# comment\nserver:\n  handler: x.y   # trailing\n  \"quoted key\": 'it''s'\n  \
         dq: \"a # b\"\n  esc: \"a\\\" # b\"\n  block: |\n  flow: [1]\n  map: {a: 1}\n\
         - item: 1\nno colon here\n: empty key\ntop: 1\nbad: \"\\x\"\n",
    );
    write(
        root,
        "app.toml",
        "top = 1\n\n[tool.x]  # comment\nname = \"n\"\narr = [1]\ninline = { a = 1 }\n\
         bad = \"\\x\"\nno equals\n = 3\nhash = 'a # b'\n[[bin]]\npath = 'p',\n",
    );
    let context = IndexerContext::new("config", root, "0.1.0").unwrap();
    index_repo_to_disk(&context, &WalkOptions::default()).unwrap();

    assert_eq!(
        keys(root, "app.json"),
        set(&["a.b", "list.[0]", "list.[1]", "list.[3].[0]", "esc"])
    );
    assert_eq!(keys(root, "bare.json"), set(&[]));
    assert_eq!(keys(root, "broken.json"), set(&[]));
    assert_eq!(
        keys(root, "app.yaml"),
        set(&[
            "server.handler",
            "server.quoted key",
            "server.dq",
            "server.esc",
            "top"
        ])
    );
    assert_eq!(
        keys(root, "app.toml"),
        set(&["top", "tool.x.name", "tool.x.hash", "bin.path"])
    );
}

#[test]
fn a_value_naming_a_symbol_references_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write(root, "src/handlers.py", "def handle_request():\n    pass\n");
    write(
        root,
        "path.json",
        "{\"handler\": \"src/handlers.py#handle_request\"}\n",
    );
    write(
        root,
        "dotted.yaml",
        "handler: src.handlers#handle_request\n",
    );
    write(
        root,
        "not.yaml",
        "url: https://host/handlers.py#handle_request\nplain: handle_request\n\
         anchor: docs#handle_request\nnumber: src/1.py#handle_request\nspaced: a b#c d\n",
    );
    let context = IndexerContext::new("config", root, "0.1.0").unwrap();
    index_repo_to_disk(&context, &WalkOptions::default()).unwrap();

    let handler = read_fragment(root, "src/handlers.py")
        .unwrap()
        .nodes()
        .iter()
        .find(|node| node.name() == Some("handle_request"))
        .unwrap()
        .id()
        .clone();
    let references = |file: &str| {
        read_fragment(root, file)
            .unwrap()
            .edges()
            .iter()
            .filter(|edge| edge.kind() == EdgeKind::References && edge.dst_id() == &handler)
            .count()
    };
    assert_eq!(references("path.json"), 1);
    assert_eq!(references("dotted.yaml"), 1);
    assert_eq!(references("not.yaml"), 0);
}
