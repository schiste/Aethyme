//! Prompts generated from a small repository built through the real indexer.

use std::path::Path;

use aethyme_graph_indexer::{IndexerContext, WalkOptions, index_repo_to_disk, link_repo};
use aethyme_graph_storage::bootstrap_repo;

use super::*;

fn built(files: &[(&str, &str)]) -> (tempfile::TempDir, std::path::PathBuf, RepositoryMap) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("shop");
    for (rel, content) in files {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    bootstrap_repo(&root, "test-engine").unwrap();
    let ctx = IndexerContext::new("shop", root.clone(), "test-engine").unwrap();
    index_repo_to_disk(&ctx, &WalkOptions::default()).unwrap();
    link_repo(&ctx).unwrap();
    let map = RepositoryMap::build(&root).unwrap();
    (dir, root, map)
}

fn shop() -> (tempfile::TempDir, std::path::PathBuf, RepositoryMap) {
    built(&[
        ("README.md", "Sells things.\n"),
        ("sub/README.md", "Sub.\n"),
        ("docs/architecture.md", "Layers.\n"),
        ("docs/hooks.md", "Hooks.\n"),
        (
            "a_entry.js",
            "const s = require('./app/setup.js');\nimport kernel from \"./lib/kernel\";\n\
             from init import nothing\nconst plain = 'bootstrap';\n",
        ),
        ("main.py", "from app.bootstrap import setup\nsetup()\n"),
        (
            "block.js",
            "'use strict';\n/**\n * Serves the shop.\n * @param port\n *\n * Second line.\n * Third line.\n */\n",
        ),
        ("empty.py", "# only a comment\n"),
        ("one.py", "'''One liner.'''\n"),
        ("plain.py", "# comment\n\nimport os\n"),
        (
            "quoted.py",
            "'''\nReads orders.\n\nWrites them.\nThird.\n'''\n",
        ),
        (
            "tool.rs",
            "/// Counts stock.\n///\n/// Twice a day.\n/// Never more.\nfn main() {}\n",
        ),
        ("app/__init__.py", "# package marker\n"),
        ("app/bootstrap.py", "def setup():\n    return 1\n"),
        ("app/container.ts", "export const container = {};\n"),
        (
            "app/orders.py",
            "class Order:\n    def __init__(self):\n        self.n = 0\n\ndef place_order():\n    return Order()\n",
        ),
        ("app/routes.py", "ROUTES = []\n"),
        ("app/service_provider.py", "PROVIDERS = []\n"),
        ("app/services.py", "SERVICES = []\n"),
        ("app/setup.js", "module.exports = 1;\n"),
        (
            "tests/test_orders.py",
            "def test_order():\n    assert True\n",
        ),
        ("tests/services.py", "def helper():\n    return 1\n"),
        ("vendor/lib.py", "def vendored():\n    return 1\n"),
        ("config/test.yaml", "runner: fast\n"),
        ("package.json", "{\"description\": \"Shop front\"}\n"),
        (".env", "PORT=1\n"),
    ])
}

fn section<'a>(prompt: &'a str, heading: &str) -> &'a str {
    let start = prompt
        .find(heading)
        .unwrap_or_else(|| panic!("no {heading:?} in {prompt}"));
    let body = &prompt[start + heading.len()..];
    &body[..body.find("\n### ").unwrap_or(body.len())]
}

#[test]
fn overview_describes_entry_points_past_boilerplate() {
    let (_dir, root, map) = shop();
    let prompt = generate_prompt(&root, &map, "Map the shop", None);
    assert!(
        prompt.starts_with("Map the shop\n\nRepository path: "),
        "{prompt}"
    );
    assert!(
        prompt.contains("use it as your starting point")
            || prompt.contains("Use it as your starting point")
    );
    assert!(section(&prompt, "### README (`README.md`)").contains("Sells things."));

    let entries = section(&prompt, "### Entry Points (root-level source files)");
    for line in [
        "- `block.js` — Serves the shop. Second line.\n",
        "- `empty.py` — source file\n",
        "- `one.py` — One liner.\n",
        "- `plain.py` — import os\n",
        "- `quoted.py` — Reads orders. Writes them.\n",
        "- `tool.rs` — Counts stock. Twice a day.\n",
    ] {
        assert!(entries.contains(line), "{line:?} in {entries}");
    }
}

#[test]
fn overview_traces_bootstrap_files_and_suggests_where_to_start() {
    let (_dir, root, map) = shop();
    let prompt = generate_prompt(&root, &map, "t", Some("overview"));

    let chain = section(&prompt, "### Bootstrap Chain");
    // Only the first root entry point that imports one is traced.
    assert!(
        chain.starts_with("\n`app/setup.js` → `lib/kernel`"),
        "{chain}"
    );
    assert!(chain.contains("`app/bootstrap.py`"), "{chain}");
    assert!(
        !chain.contains("`init`"),
        "a bare module name is not a path: {chain}"
    );

    let structure = section(&prompt, "### Structure (top directories by file count)");
    assert!(structure.contains("- `app/` ("), "{structure}");
    assert!(
        !structure.contains("vendor/"),
        "vendored code is left out: {structure}"
    );

    let starting = section(&prompt, "### Suggested Starting Files");
    for line in [
        "- `docs/architecture.md` — architecture documentation",
        "- `app/container.ts` — service/DI wiring",
        "- `app/service_provider.py` — service/DI wiring",
        "- `app/services.py` — service/DI wiring",
        "- `app/routes.py` — route definitions",
        "- `docs/hooks.md` — extensibility documentation",
    ] {
        assert!(starting.contains(line), "{line:?} in {starting}");
    }
    assert!(!starting.contains("tests/services.py"), "{starting}");
}

#[test]
fn testing_docs_and_config_focus_each_list_their_own_files() {
    let (_dir, root, map) = shop();

    let testing = generate_prompt(&root, &map, "t", Some("testing"));
    assert!(
        testing.contains("maps the testing infrastructure"),
        "{testing}"
    );
    assert!(testing.contains("**Test files:** 2"), "{testing}");
    assert!(
        section(&testing, "### Test Configuration")
            .contains("**config/test.yaml:**\n```\nrunner: fast\n```")
    );
    assert!(section(&testing, "### Test Directories").contains("- `tests/` (2 test files)"));

    for focus in ["docs", "documentation"] {
        let docs = generate_prompt(&root, &map, "t", Some(focus));
        assert!(docs.contains("**Documentation files:** 4"), "{docs}");
        assert!(
            section(&docs, "### READMEs").contains("- `sub/README.md`"),
            "{docs}"
        );
        assert!(section(&docs, "### Architecture Docs").contains("- `docs/architecture.md`"));
        assert!(section(&docs, "### Other Documentation").contains("- `docs/hooks.md`"));
    }

    for focus in ["configs", "configuration"] {
        let configs = generate_prompt(&root, &map, "t", Some(focus));
        assert!(configs.contains("**Configuration files:** 3"), "{configs}");
        let roots = section(&configs, "### Root Configuration");
        assert!(roots.contains("**.env:**\n```\nPORT=1\n```"), "{roots}");
        assert!(roots.contains("**package.json:**"), "{roots}");
        assert!(!roots.contains("config/test.yaml"), "{roots}");
    }
}

#[test]
fn area_and_subsystem_context_list_only_that_directory() {
    let (_dir, root, map) = shop();

    let area = generate_prompt(&root, &map, "t", Some("app"));
    assert!(area.contains("**Area:** `app/` (8 files)"), "{area}");
    assert!(section(&area, "### Key Files").contains("- `app/__init__.py`: # package marker"));
    assert!(area.contains("class `Order` in `app/orders.py`"), "{area}");
    assert!(!area.contains("vendored"), "{area}");

    for name in ["app", "app/"] {
        let context = generate_subsystem_context(&root, &map, name);
        assert!(
            context.starts_with("## Subsystem Detail: `app/`\n\n**Files:** 8\n"),
            "{context}"
        );
        assert!(context.contains("### Classes\n- class `Order` in `app/orders.py`\n"));
        assert!(
            context.contains("- `place_order()` in `app/orders.py`"),
            "{context}"
        );
        assert!(
            context.contains("- `setup()` in `app/bootstrap.py`"),
            "{context}"
        );
        assert!(!context.contains("__init__()"), "{context}");
        assert!(!context.contains("vendored"), "{context}");
    }
    let absent = generate_subsystem_context(Path::new("/nonexistent"), &map, "nothing");
    assert_eq!(absent, "## Subsystem Detail: `nothing/`\n\n**Files:** 0\n");
}

#[test]
fn unreadable_files_are_described_without_their_content() {
    let (_dir, root, map) = shop();
    std::fs::remove_dir_all(&root).unwrap();

    let prompt = generate_prompt(&root, &map, "t", None);
    assert!(!prompt.contains("### README"), "{prompt}");
    assert!(prompt.contains("- `tool.rs` — source file\n"), "{prompt}");
    assert_eq!(describe_manifest(&root, "Cargo.toml"), "project manifest");
}

#[test]
fn manifests_are_described_by_their_kind() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cases = [
        (
            "composer.json",
            "{\"description\": \"A PHP app\"}",
            "A PHP app",
        ),
        ("composer.json", "{}", "PHP dependencies"),
        (
            "package.json",
            "{\"description\" : \"A JS app\"}",
            "A JS app",
        ),
        (
            "package.json",
            "{\"description\": 3}",
            "JS/Node dependencies",
        ),
        ("Cargo.toml", "[package]\n", "Rust project manifest"),
        ("pyproject.toml", "", "Python project manifest"),
        ("setup.py", "", "Python project manifest"),
        ("setup.cfg", "", "Python project manifest"),
        ("Gemfile", "", "Ruby dependencies"),
        ("go.mod", "", "Go module definition"),
        ("build.gradle", "", "project manifest"),
    ];
    for (name, content, expected) in cases {
        std::fs::write(root.join(name), content).unwrap();
        assert_eq!(describe_manifest(root, name), expected, "{name} {content}");
    }
}
