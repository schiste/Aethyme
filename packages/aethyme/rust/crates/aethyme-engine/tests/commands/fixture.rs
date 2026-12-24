//! The shared fixture repository and the command runners.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use aethyme_graph_indexer::{IndexerContext, WalkOptions, index_repo_to_disk, link_repo};
use aethyme_graph_storage::bootstrap_repo;

pub fn write(root: &Path, rel: &str, content: &str) {
    let full = root.join(rel);
    std::fs::create_dir_all(full.parent().unwrap()).unwrap();
    std::fs::write(full, content).unwrap();
}

/// A repository in a directory with a fixed name, so node ids are
/// predictable. The temporary directory owns it.
pub struct Fixture {
    _dir: tempfile::TempDir,
    pub root: PathBuf,
}

impl Fixture {
    pub fn path(&self) -> &str {
        self.root.to_str().unwrap()
    }
}

/// Source files plus committed graph fragments, without a graph store.
pub fn fragments(name: &str, files: &[(&str, &str)]) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join(name);
    for (rel, content) in files {
        write(&root, rel, content);
    }
    bootstrap_repo(&root, "test-engine").expect("bootstrap graph layout");
    let ctx = IndexerContext::new(name, root.clone(), "test-engine").unwrap();
    index_repo_to_disk(&ctx, &WalkOptions::default()).expect("write fragments");
    link_repo(&ctx).expect("link calls");
    Fixture { _dir: dir, root }
}

pub const FILES: &[(&str, &str)] = &[
    ("README.md", "# Command fixture\n\nToken handling.\n"),
    (
        "docs/architecture.md",
        "# Architecture\n\nSee load_token.\n",
    ),
    (
        "src/auth/token.py",
        "class TokenLoader:\n    def load(self):\n        return load_token()\n\n\
         def load_token():\n    return 'token'\n\ndef orphan_helper():\n    return 0\n",
    ),
    (
        "src/web/handler.py",
        "from src.auth.token import load_token\n\ndef handle_request():\n    return load_token()\n",
    ),
    ("pyproject.toml", "[project]\nname = \"cmdrepo\"\n"),
];

/// The command fixture with fragments only.
pub fn unindexed() -> Fixture {
    fragments("cmdrepo", FILES)
}

/// The command fixture with its graph store built.
pub fn indexed() -> Fixture {
    let fixture = unindexed();
    ok(&engine(&["index", "--repo", fixture.path()]));
    fixture
}

pub fn engine(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_aethyme-engine-cli"))
        .args(args)
        .output()
        .expect("spawn aethyme-engine-cli")
}

pub fn router(args: &[&str]) -> Output {
    Command::new(aethyme_testkit::aethyme_bin())
        .args(args)
        .output()
        .expect("spawn aethyme")
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Assert success and return standard output.
pub fn ok(output: &Output) -> String {
    assert!(
        output.status.success(),
        "stdout={}\nstderr={}",
        stdout(output),
        stderr(output)
    );
    stdout(output)
}

pub fn json(output: &Output) -> serde_json::Value {
    let text = ok(output);
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{error}: {text}"))
}

/// Assert the exit code and that standard error says why.
pub fn fails(output: &Output, code: i32, message: &str) {
    assert_eq!(
        output.status.code(),
        Some(code),
        "stdout={}\nstderr={}",
        stdout(output),
        stderr(output)
    );
    assert!(
        stderr(output).contains(message),
        "expected {message:?} in {}",
        stderr(output)
    );
}

/// The strings of one array field.
pub fn strings(value: &serde_json::Value) -> Vec<&str> {
    value
        .as_array()
        .unwrap_or_else(|| panic!("not an array: {value}"))
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect()
}
