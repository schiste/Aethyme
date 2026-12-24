//! The declaration and import forms of PHP, TypeScript and Python that become
//! nodes, and the TypeScript imports a call is linked through.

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
    let context = IndexerContext::new("forms", temp.path(), "0.1.0").unwrap();
    index_repo_to_disk(&context, &WalkOptions::default()).unwrap();
    link_repo(&context).unwrap();
    temp
}

fn assert_nodes(root: &Path, file: &str, expected: &[(NodeKind, &str)]) {
    let fragment = read_fragment(root, file).unwrap();
    let found: Vec<(NodeKind, Option<&str>)> = fragment
        .nodes()
        .iter()
        .map(|node| (node.kind(), node.name()))
        .collect();
    for (kind, name) in expected {
        assert!(
            found.contains(&(*kind, Some(*name))),
            "{file}: {kind:?} `{name}` missing from {found:?}"
        );
    }
}

fn import_count(root: &Path, file: &str) -> usize {
    read_fragment(root, file)
        .unwrap()
        .edges()
        .iter()
        .filter(|edge| edge.kind() == EdgeKind::Imports)
        .count()
}

#[test]
fn php_declarations_in_a_namespace_and_every_use_form() {
    let temp = indexed(&[(
        "src/Thing.php",
        "<?php\nnamespace App {\nuse Vendor\\Plain;\nuse function Vendor\\helper;\n\
         use const Vendor\\LIMIT;\nuse Vendor\\Group\\{First, Second as Other};\n\
         const ONE = 1, TWO = 2;\nfunction free(int $a, ...$rest) {}\n\
         interface Shape { public function area(): int; }\n\
         trait Named { protected static function name() {} }\n\
         class Box { private $x;\n  public function __construct(private int $w, $h = 2) {}\n\
         final public function seal() {}\n  function open() {} }\n}\n",
    )]);
    assert_nodes(
        temp.path(),
        "src/Thing.php",
        &[
            (NodeKind::GlobalVariable, "ONE"),
            (NodeKind::GlobalVariable, "TWO"),
            (NodeKind::Function, "free"),
            (NodeKind::Interface, "Shape"),
            (NodeKind::Method, "area"),
            (NodeKind::Trait, "Named"),
            (NodeKind::Method, "name"),
            (NodeKind::Class, "Box"),
            (NodeKind::Method, "__construct"),
            (NodeKind::Method, "seal"),
            (NodeKind::Method, "open"),
        ],
    );
    assert_eq!(import_count(temp.path(), "src/Thing.php"), 5);
}

#[test]
fn typescript_declarations_and_default_exports() {
    let temp = indexed(&[
        (
            "src/a.ts",
            "export default function main({ a }: Options, [b]: number[], c = 1) {}\n\
             export interface Options { a: number }\nexport type Id = string;\n\
             export enum Color { Red }\nexport const one = 1, two = 2;\n\
             class Holder {\n  static make() { helper(); }\n  'quoted name'() {}\n\
             [computed]() {}\n}\n",
        ),
        ("src/b.ts", "export default class Widget { run() {} }\n"),
        ("src/c.ts", "export default interface Shape {}\n"),
        ("src/d.ts", "export default (function named() {});\n"),
        ("src/e.ts", "export default (class Wrapped {});\n"),
        ("src/f.tsx", "export function View() { return <div />; }\n"),
        (
            "src/g.cjs",
            "function legacy() {}\nmodule.exports = legacy;\n",
        ),
        ("src/broken.ts", "function ( {\n"),
    ]);
    let root = temp.path();
    assert_nodes(
        root,
        "src/a.ts",
        &[
            (NodeKind::Function, "main"),
            (NodeKind::Interface, "Options"),
            (NodeKind::TypeAlias, "Id"),
            (NodeKind::Enum, "Color"),
            (NodeKind::GlobalVariable, "one"),
            (NodeKind::GlobalVariable, "two"),
            (NodeKind::Class, "Holder"),
            (NodeKind::Method, "make"),
            (NodeKind::Method, "quoted name"),
        ],
    );
    assert_nodes(root, "src/b.ts", &[(NodeKind::Class, "Widget")]);
    assert_nodes(root, "src/c.ts", &[(NodeKind::Interface, "Shape")]);
    assert_nodes(root, "src/d.ts", &[(NodeKind::Function, "named")]);
    assert_nodes(root, "src/e.ts", &[(NodeKind::Class, "Wrapped")]);
    assert_nodes(root, "src/f.tsx", &[(NodeKind::Function, "View")]);
    assert_nodes(root, "src/g.cjs", &[(NodeKind::Function, "legacy")]);
    let broken = read_fragment(root, "src/broken.ts").unwrap();
    assert_eq!(broken.nodes().len(), 1, "only the file node");
}

#[test]
fn typescript_calls_are_linked_through_named_and_namespace_imports() {
    let temp = indexed(&[
        (
            "src/util.ts",
            "export function helper() {}\nexport function other() {}\n",
        ),
        (
            "src/named.ts",
            "import { helper as h } from './util';\nexport function f() { h(); }\n",
        ),
        (
            "src/spaced.ts",
            "import * as u from './util';\nexport function f() { u.helper(); }\n",
        ),
        (
            "src/external.ts",
            "import { helper } from 'library';\nexport function f() { helper(); }\n",
        ),
    ]);
    let id = read_fragment(temp.path(), "src/util.ts")
        .unwrap()
        .nodes()
        .iter()
        .find(|node| node.name() == Some("helper"))
        .unwrap()
        .id()
        .clone();
    let calls = |file: &str| {
        read_fragment(temp.path(), file)
            .unwrap()
            .edges()
            .iter()
            .any(|edge| edge.kind() == EdgeKind::Calls && edge.dst_id() == &id)
    };
    assert!(calls("src/named.ts"));
    assert!(calls("src/spaced.ts"));
    assert!(!calls("src/external.ts"));
}

#[test]
fn python_methods_and_module_assignments() {
    let temp = indexed(&[(
        "m.py",
        "LIMIT = 1\nNAME: str = 'x'\nfirst, second = 1, 2\nobj.attr = 1\nobj.other: int = 2\n\
         @decorated\nclass _Hidden:\n    field = 1\n    @staticmethod\n    def make(a, *args, **kw):\n        pass\n\
         \n    async def run(self, b: int = 1, *, c=None):\n        pass\n",
    )]);
    assert_nodes(
        temp.path(),
        "m.py",
        &[
            (NodeKind::GlobalVariable, "LIMIT"),
            (NodeKind::GlobalVariable, "NAME"),
            (NodeKind::Class, "_Hidden"),
            (NodeKind::Method, "make"),
            (NodeKind::Method, "run"),
        ],
    );
}
