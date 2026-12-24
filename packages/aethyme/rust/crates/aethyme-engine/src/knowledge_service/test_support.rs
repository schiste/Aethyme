//! Shared fixtures for the knowledge tests. Feature flags are process-wide, so
//! every test that needs one runs its body in a child copy of the test binary.
use aethyme_graph_storage::knowledge as store;
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const CHILD: &str = "AETHYME_TEST_CHILD";

/// The writer and reader grants most fixtures need.
pub(crate) const ALL: &[(&str, &str)] = &[
    ("AETHYME_KNOWLEDGE_K2", "1"),
    ("AETHYME_KNOWLEDGE_K4", "1"),
    ("AETHYME_KNOWLEDGE_K6", "1"),
];

/// True inside the child that should run the test body.
pub(crate) fn is_child() -> bool {
    std::env::var_os(CHILD).is_some()
}

/// Run `test` (a `module_path!()` and a function name) alone in a child whose
/// environment holds `env` and nothing of the caller's Aethyme or Git settings.
pub(crate) fn spawn(test: &str, env: &[(&str, &str)], stdin: &[u8]) -> Output {
    spawn_in(&std::env::temp_dir(), test, env, stdin)
}

/// `spawn` with the child's current directory.
pub(crate) fn spawn_in(dir: &Path, test: &str, env: &[(&str, &str)], stdin: &[u8]) -> Output {
    let name = test.split_once("::").map_or(test, |(_, rest)| rest);
    let private = tempfile::tempdir().unwrap();
    let base = private.path().canonicalize().unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", name, "--nocapture", "--test-threads=1"]);
    for (key, _) in std::env::vars_os() {
        let text = key.to_string_lossy();
        if text.starts_with("AETHYME_") || text.starts_with("GIT_") {
            command.env_remove(&key);
        }
    }
    command
        .current_dir(dir)
        .env_remove("XDG_CACHE_HOME")
        .env("HOME", &base)
        .env("TMPDIR", &base)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(CHILD, "1")
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    // A child that never reads may close the pipe first.
    let _ = child.stdin.take().unwrap().write_all(stdin);
    let output = child.wait_with_output().unwrap();
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && out.contains("1 passed"),
        "child {name} failed:\n{out}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

/// True in the child. In the parent, run the child and return false.
pub(crate) fn isolated(test: &str, env: &[(&str, &str)]) -> bool {
    if is_child() {
        return true;
    }
    spawn(test, env, b"");
    false
}

pub(crate) fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .args([
            "-c",
            "user.name=Tester",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

pub(crate) fn write(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

/// A temporary Git checkout holding `files` in one commit.
pub(crate) fn repo(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    for (path, text) in files {
        write(&root, path, text);
    }
    commit(&root, "fixture");
    (dir, root)
}

pub(crate) fn commit(root: &Path, message: &str) {
    git(root, &["add", "-A", "-f", "."]);
    git(root, &["commit", "-q", "--allow-empty", "-m", message]);
}

pub(crate) const NOTES: &str = "Always queue builds\n\nNever skip checks\n";

/// One requirement and one document quoting `NOTES.md`.
pub(crate) fn selection() -> Value {
    json!({"domain":"product","documents":[
        {"slug":"queue","kind":"requirement","title":"Build queue","language":"en","path":"NOTES.md","first":1,"last":1},
        {"slug":"checks","title":"Checks","language":"en","path":"NOTES.md","first":3,"last":3,"references":["queue"]}]})
}

/// Publish `selection` into `root` through curation and return the record IDs
/// in the order the selection lists them.
pub(crate) fn curate(root: &Path, selection: &Value) -> Vec<String> {
    let snapshot = store::load(root).unwrap();
    let parse = |value: &Value| serde_json::from_value(value.clone()).unwrap();
    let preview = super::curate::run(root, &snapshot, parse(selection), "preview").unwrap();
    let chosen = &preview["result"]["selection"];
    let token = preview["result"]["candidate_revision"].as_str().unwrap();
    super::curate::run(root, &snapshot, parse(chosen), token).unwrap();
    chosen["documents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap().to_owned())
        .collect()
}

/// A checkout with the two curated records.
pub(crate) fn catalogue() -> (tempfile::TempDir, PathBuf, Vec<String>) {
    let (dir, root) = repo(&[("NOTES.md", NOTES)]);
    let ids = curate(&root, &selection());
    (dir, root, ids)
}

/// An in-memory public domain to hang records on.
pub(crate) fn domain(id: &str) -> store::Entry {
    serde_json::from_value(json!({
        "node":{"id":id,"kind":"domain","layer":"intent","home":null,"partial":false,"source":null,"profile":null},
        "governance":{"parent":null,"policy":{"visibility":"public","denied":[]}},
        "terms":null,"resource":null,"links":[]}))
    .unwrap()
}

/// An in-memory draft record in `home`, quoting line 1 of `docs/<id>.md`.
pub(crate) fn record(id: &str, title: &str, body: &str) -> store::Entry {
    let path = format!("docs/{id}.md");
    serde_json::from_value(json!({
        "node":{"id":id,"kind":"requirement","layer":"intent","home":"home","partial":false,
            "source":{"path":path,"revision":"one","start_line":1,"end_line":1},"profile":{"id":id,"revision":"one"}},
        "governance":null,"terms":null,"links":[],
        "resource":{"id":id,"revision":"one",
            "lifecycle":{"editorial":"draft","applicability":"current","implementation":"not_applicable","authority":"advisory","visibility":"public"},
            "provenance":{"source":path,"source_revision":"one","actor":"automation","rationale":"Selected public document excerpt"},
            "editions":[{"language":"en","edition":"source","title":title,"body":body}]}}))
    .unwrap()
}

/// A snapshot holding one public domain `home` and `records`.
pub(crate) fn snapshot(records: Vec<store::Entry>) -> store::Snapshot {
    let mut snapshot = store::Snapshot::default();
    snapshot.entries.insert("home".into(), domain("home"));
    for entry in records {
        snapshot.entries.insert(entry.node.id.clone(), entry);
    }
    snapshot
}

/// Add a copy of record `like` marked partial. Publication policy cannot judge
/// a catalogue holding one, so it refuses every candidate.
pub(crate) fn add_partial_record(root: &Path, like: &str) {
    let snapshot = store::load(root).unwrap();
    let mut entry = snapshot.entries[like].clone();
    let id = "document_partial_AAAAAAAAAA".to_owned();
    entry.node.id = id.clone();
    entry.node.partial = true;
    entry.node.profile.as_mut().unwrap().id = id.clone();
    entry.resource.as_mut().unwrap().id = id;
    entry.links.clear();
    let request = store::Request {
        expected_revision: snapshot.revision,
        idempotency_key: "partial".into(),
        changes: vec![store::Change::Create {
            entry: Box::new(entry),
        }],
    };
    store::mutate(root, &request, false).unwrap();
}

/// Every file of the catalogue with its bytes.
pub(crate) fn catalogue_files(root: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(root.join(".aethyme/knowledge"))
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.path().is_file())
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            (name, std::fs::read(entry.path()).unwrap())
        })
        .collect()
}
