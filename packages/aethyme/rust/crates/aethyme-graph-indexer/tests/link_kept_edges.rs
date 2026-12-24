//! Imports that name something in the repository by a path other than its
//! repository path stay linked, and a real tie stays unresolved.

use std::path::Path;

use aethyme_graph_indexer::{IndexerContext, WalkOptions, index_repo_to_disk, link_repo};
use aethyme_graph_schema::{EdgeKind, NodeKind};
use aethyme_graph_storage::read_fragment;

/// The files, the importing file, and the file and symbol its import names.
type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a str, &'a str, &'a str);

fn indexed(files: &[(&str, &str)]) -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    for (relative, contents) in files {
        let path = temp.path().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }
    let context = IndexerContext::new("kept", temp.path(), "0.1.0").unwrap();
    index_repo_to_disk(&context, &WalkOptions::default()).unwrap();
    link_repo(&context).unwrap();
    temp
}

fn imports(root: &Path, importer: &str, file: &str, symbol: &str) -> bool {
    let target = read_fragment(root, file).unwrap();
    let id = target
        .nodes()
        .iter()
        .find(|node| {
            if symbol.is_empty() {
                node.kind() == NodeKind::File
            } else {
                node.name() == Some(symbol)
            }
        })
        .unwrap()
        .id()
        .clone();
    read_fragment(root, importer)
        .unwrap()
        .edges()
        .iter()
        .any(|edge| edge.kind() == EdgeKind::Imports && edge.dst_id() == &id)
}

const DEF: &str = "def helper():\n    pass\n";
const RS: &str = "pub fn helper() {}\n";

#[test]
fn imports_through_source_roots_and_reexports_stay_linked() {
    let cases: &[Case] = &[
        (
            "python src layout",
            &[
                ("app.py", "from pkg.util import helper\n"),
                ("src/pkg/__init__.py", ""),
                ("src/pkg/util.py", DEF),
            ],
            "app.py",
            "src/pkg/util.py",
            "helper",
        ),
        (
            "python script sibling",
            &[
                ("scripts/run.py", "from util import helper\n"),
                ("scripts/util.py", DEF),
            ],
            "scripts/run.py",
            "scripts/util.py",
            "helper",
        ),
        (
            "python project directory",
            &[
                ("app/main.py", "from lib.util import helper\n"),
                ("libs/one/pyproject.toml", "[project]\nname = 'lib'\n"),
                ("libs/one/lib/__init__.py", ""),
                ("libs/one/lib/util.py", DEF),
            ],
            "app/main.py",
            "libs/one/lib/util.py",
            "helper",
        ),
        (
            "python package re-export",
            &[
                ("app.py", "from pkg import helper\n"),
                ("pkg/__init__.py", "from .util import helper\n"),
                ("pkg/util.py", DEF),
            ],
            "app.py",
            "pkg/util.py",
            "helper",
        ),
        (
            "python star re-export",
            &[
                ("app.py", "from pkg import helper\n"),
                ("pkg/__init__.py", "from .util import *\n"),
                ("pkg/util.py", DEF),
            ],
            "app.py",
            "pkg/util.py",
            "helper",
        ),
        (
            "python submodule",
            &[
                ("app.py", "from pkg import util\n"),
                ("pkg/__init__.py", ""),
                ("pkg/util.py", DEF),
            ],
            "app.py",
            "pkg/util.py",
            "",
        ),
        (
            "rust module tree",
            &[
                ("src/lib.rs", "mod api;\nmod store;\n"),
                ("src/api.rs", "use crate::store::helper;\n"),
                ("src/store.rs", RS),
            ],
            "src/api.rs",
            "src/store.rs",
            "helper",
        ),
        (
            "rust default layout without mod declarations",
            &[
                ("src/api.rs", "use crate::store::helper;\n"),
                ("src/store.rs", RS),
            ],
            "src/api.rs",
            "src/store.rs",
            "helper",
        ),
        (
            "rust re-export",
            &[
                (
                    "src/lib.rs",
                    "mod api;\nmod store;\npub use store::helper;\n",
                ),
                ("src/api.rs", "use crate::helper;\n"),
                ("src/store.rs", RS),
            ],
            "src/api.rs",
            "src/store.rs",
            "helper",
        ),
        (
            "rust function re-exported under its module's name",
            &[
                ("src/lib.rs", "mod api;\nmod run;\npub use run::run;\n"),
                ("src/api.rs", "use crate::run;\n"),
                ("src/run.rs", "pub fn run() {}\n"),
            ],
            "src/api.rs",
            "src/run.rs",
            "run",
        ),
        (
            "rust workspace crate",
            &[
                (
                    "app/Cargo.toml",
                    "[package]\nname = \"app\"\n[dependencies]\nmy-core = { path = \"../core\" }\n",
                ),
                ("app/src/main.rs", "use my_core::helper;\n"),
                ("core/Cargo.toml", "[package]\nname = \"my-core\"\n"),
                ("core/src/lib.rs", RS),
            ],
            "app/src/main.rs",
            "core/src/lib.rs",
            "helper",
        ),
        (
            "php declared namespace",
            &[
                ("web/index.php", "<?php\nuse App\\Models\\User;\n"),
                (
                    "models/User.php",
                    "<?php\nnamespace App\\Models;\nclass User {}\n",
                ),
                ("other/User.php", "<?php\nnamespace Other;\nclass User {}\n"),
            ],
            "web/index.php",
            "models/User.php",
            "User",
        ),
        (
            "typescript before compiled javascript",
            &[
                ("app.ts", "import { helper } from './util';\n"),
                ("util.js", "export function helper() {}\n"),
                ("util.ts", "export function helper() {}\n"),
            ],
            "app.ts",
            "util.ts",
            "helper",
        ),
    ];
    let lost: Vec<&str> = cases
        .iter()
        .filter(|(_, files, importer, file, symbol)| {
            let temp = indexed(files);
            !imports(temp.path(), importer, file, symbol)
        })
        .map(|case| case.0)
        .collect();
    assert!(lost.is_empty(), "lost imports: {lost:?}");
}

#[test]
fn two_equally_good_modules_leave_the_import_unresolved() {
    let temp = indexed(&[
        ("app/main.py", "from lib.util import helper\n"),
        ("one/src/lib/__init__.py", ""),
        ("one/src/lib/util.py", DEF),
        ("two/src/lib/__init__.py", ""),
        ("two/src/lib/util.py", DEF),
    ]);
    for file in ["one/src/lib/util.py", "two/src/lib/util.py"] {
        assert!(
            !imports(temp.path(), "app/main.py", file, "helper"),
            "{file}"
        );
    }
}
