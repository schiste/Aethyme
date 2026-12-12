use super::*;
use crate::main_graph::snapshot;
use aethyme_graph_indexer::import_map::build_import_map;
use aethyme_graph_storage::main_graph::{
    MAIN_GRAPH_SCHEMA_VERSION, MainGraphMeta, publish_generation,
};

struct Fixture {
    repo: tempfile::TempDir,
    graph: tempfile::TempDir,
}

/// The first real `git` executable on PATH. A hard-coded Homebrew path only
/// exists on macOS, and the CI shards run on Linux; a shell-script shim (the
/// local `cto_bin` git wrapper rewrites `git diff`) is skipped by refusing
/// anything that starts with `#!`, as `tests/post_merge_cleanup_cli.rs` does.
fn real_git() -> std::path::PathBuf {
    use std::io::Read;

    std::env::split_paths(&std::env::var_os("PATH").expect("PATH"))
        .map(|dir| dir.join("git"))
        .find(|candidate| {
            let Ok(mut file) = std::fs::File::open(candidate) else {
                return false;
            };
            let mut magic = [0u8; 2];
            file.read_exact(&mut magic).is_ok() && &magic != b"#!"
        })
        .expect("a real git executable on PATH")
}

fn git(root: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new(real_git())
        .args(args)
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

impl Fixture {
    fn new() -> Self {
        let repo = tempfile::tempdir().unwrap();
        git(repo.path(), &["init", "-q", "-b", "main"]);
        Self {
            repo,
            graph: tempfile::tempdir().unwrap(),
        }
    }

    fn root(&self) -> PathBuf {
        std::fs::canonicalize(self.repo.path()).unwrap()
    }

    fn write(&self, path: &str, content: &str) {
        let full = self.root().join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, content).unwrap();
    }

    fn remove(&self, path: &str) {
        std::fs::remove_file(self.root().join(path)).unwrap();
    }

    fn commit(&self, message: &str) -> String {
        git(&self.root(), &["add", "-A"]);
        git(&self.root(), &["commit", "-q", "-m", message]);
        git(&self.root(), &["rev-parse", "HEAD"])
    }

    /// Commit on main, move the tracking ref there, and publish its map.
    fn publish_main(&self, message: &str) -> String {
        let head = self.commit(message);
        git(
            &self.root(),
            &["update-ref", "refs/remotes/origin/main", &head],
        );
        git(
            &self.root(),
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        let tree = snapshot(&self.root(), &head).unwrap();
        let mut reader = CatFile::spawn(&self.root()).unwrap();
        let (map, stats) =
            build_import_map(tree, None, &BuildOptions::default(), &mut reader).unwrap();
        let meta = MainGraphMeta {
            schema: MAIN_GRAPH_SCHEMA_VERSION,
            commit: head.clone(),
            tracking_ref: "origin/main".into(),
            built_at_ms: 1,
            engine_version: "test".into(),
            files: stats.files,
            parsed_files: stats.parsed_files,
            edges: stats.edges,
            unresolved_local: stats.unresolved_local,
            incremental: false,
            base_commit: None,
            files_reparsed: stats.files_reparsed,
            incremental_chain: 0,
            last_full_build_ms: 1,
            phases_ms: Default::default(),
            coverage: Default::default(),
        };
        publish_generation(self.graph.path(), &meta, &map).unwrap();
        head
    }

    fn block(&self, head: &str) -> Option<RelatedBlock> {
        for_push_with(
            &self.root(),
            head,
            Some(self.graph.path().to_path_buf()),
            Duration::from_secs(20),
        )
    }
}

fn paths(value: &serde_json::Value) -> Vec<String> {
    value["paths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|path| path.as_str().unwrap().to_string())
        .collect()
}

fn entry<'a>(block: &'a RelatedBlock, path: &str) -> &'a serde_json::Value {
    block.json["changed"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == path)
        .unwrap_or_else(|| panic!("no entry for {path}: {}", block.json))
}

fn base_repo() -> Fixture {
    let fixture = Fixture::new();
    fixture.write("src/a.ts", "export const a = 1;\n");
    fixture.write(
        "src/b.ts",
        "import { a } from './a';\nexport const b = a;\n",
    );
    fixture.write("src/a.test.ts", "import { a } from './a';\n");
    fixture.write("docs/a.md", "See [a](../src/a.ts).\n");
    fixture.publish_main("main");
    fixture
}

#[test]
fn a_modified_file_lists_its_tests_importers_and_docs_labelled_with_main() {
    let fixture = base_repo();
    fixture.write("src/a.ts", "export const a = 2;\n");
    let head = fixture.commit("change a");

    let block = fixture.block(&head).expect("a block");
    let file = entry(&block, "src/a.ts");
    assert_eq!(file["change"], "modified");
    assert_eq!(paths(&file["tests"]), vec!["src/a.test.ts"]);
    assert_eq!(paths(&file["importers"]), vec!["src/b.ts"]);
    assert_eq!(paths(&file["docs"]), vec!["docs/a.md"]);
    assert_eq!(block.json["status"], "complete");
    assert_eq!(block.json["overlay_files"], 1);
    let label = block.json["label"].as_str().unwrap();
    assert!(
        label.starts_with("as of main@") && label.ends_with("0 commits behind origin/main"),
        "{label}"
    );
    assert!(block.lines[0].contains("as of main@"), "{:?}", block.lines);
    assert!(block.lines.len() <= MAX_LINES);
}

#[test]
fn the_map_is_corrected_for_the_pushed_head() {
    let fixture = base_repo();
    // A new test and a new importer exist only at the pushed head.
    fixture.write("src/a.extra.test.ts", "import { a } from './a';\n");
    fixture.write("src/c.ts", "import { a } from './a';\n");
    fixture.write("src/a.ts", "export const a = 3;\n");
    let head = fixture.commit("add");

    let block = fixture.block(&head).expect("a block");
    let file = entry(&block, "src/a.ts");
    let tests = paths(&file["tests"]);
    assert!(
        tests.contains(&"src/a.extra.test.ts".to_string()),
        "{tests:?}"
    );
    assert!(tests.contains(&"src/a.test.ts".to_string()), "{tests:?}");
    assert_eq!(
        file["tests"]["in_diff"],
        json!(["src/a.extra.test.ts"]),
        "tests the push adds are marked"
    );
    assert!(paths(&file["importers"]).contains(&"src/c.ts".to_string()));
    assert_eq!(block.json["overlay_files"], 3);
}

#[test]
fn an_overlay_resolves_aliases_with_the_configs_the_map_carries() {
    let fixture = Fixture::new();
    fixture.write(
        "tsconfig.json",
        "{\"compilerOptions\":{\"baseUrl\":\".\",\"paths\":{\"@/*\":[\"src/*\"]}}}\n",
    );
    fixture.write("src/lib/a.ts", "export const a = 1;\n");
    fixture.write("src/lib/a.test.ts", "import { a } from '@/lib/a';\n");
    fixture.publish_main("main");
    // Only the pushed head has this importer; its alias needs the tsconfig,
    // which the overlay must find without asking Git for it again.
    fixture.write("src/lib/b.ts", "import { a } from '@/lib/a';\n");
    fixture.write("src/lib/a.ts", "export const a = 2;\n");
    let head = fixture.commit("add b");

    let block = fixture.block(&head).expect("a block");
    let file = entry(&block, "src/lib/a.ts");
    assert_eq!(block.json["status"], "complete", "{}", block.json);
    assert_eq!(paths(&file["tests"]), vec!["src/lib/a.test.ts"]);
    assert!(
        paths(&file["importers"]).contains(&"src/lib/b.ts".to_string()),
        "{}",
        block.json
    );
}

#[test]
fn a_deleted_file_that_is_still_imported_is_a_warning() {
    let fixture = base_repo();
    fixture.remove("src/a.ts");
    let head = fixture.commit("delete a");

    let block = fixture.block(&head).expect("a block");
    let file = entry(&block, "src/a.ts");
    assert_eq!(file["change"], "deleted");
    let importers = paths(&file["still_imported_by"]);
    assert!(importers.contains(&"src/b.ts".to_string()), "{importers:?}");
    assert!(
        block
            .lines
            .iter()
            .any(|line| line.contains("Warning: src/a.ts is deleted but still imported by")),
        "{:?}",
        block.lines
    );
}

#[test]
fn deleting_a_file_together_with_its_importers_is_not_a_warning() {
    let fixture = base_repo();
    fixture.remove("src/a.ts");
    fixture.remove("src/b.ts");
    fixture.remove("src/a.test.ts");
    let head = fixture.commit("delete the cluster");

    let block = fixture.block(&head);
    assert!(
        block.is_none_or(|block| !block.lines.iter().any(|line| line.contains("Warning"))),
        "importers deleted in the same push do not warn"
    );
}

#[test]
fn a_renamed_file_warns_for_importers_of_the_old_path() {
    let fixture = base_repo();
    git(&fixture.root(), &["mv", "src/a.ts", "src/renamed.ts"]);
    let head = fixture.commit("rename a");

    let block = fixture.block(&head).expect("a block");
    let file = entry(&block, "src/renamed.ts");
    assert_eq!(file["change"], "renamed");
    assert_eq!(file["from"], "src/a.ts");
    assert!(
        paths(&file["still_imported_by"]).contains(&"src/b.ts".to_string()),
        "{file}"
    );
}

#[test]
fn a_map_far_behind_the_head_answers_from_main_and_says_so() {
    let fixture = base_repo();
    for number in 0..(OVERLAY_CAP + 1) {
        fixture.write(&format!("gen/f{number}.ts"), "export const x = 1;\n");
    }
    fixture.write("src/a.ts", "export const a = 2;\n");
    let head = fixture.commit("many");

    let block = fixture.block(&head).expect("a block");
    assert_eq!(block.json["status"], "partial");
    assert_eq!(block.json["overlay_files"], 0);
    assert!(
        block.json["reason"]
            .as_str()
            .unwrap()
            .contains("behind your HEAD"),
        "{}",
        block.json
    );
    assert_eq!(
        paths(&entry(&block, "src/a.ts")["tests"]),
        vec!["src/a.test.ts"],
        "main's answer is still given"
    );
}

#[test]
fn a_changed_tsconfig_is_partial_not_a_full_reparse() {
    let fixture = base_repo();
    fixture.write("tsconfig.json", "{\"compilerOptions\":{}}\n");
    fixture.write("src/a.ts", "export const a = 2;\n");
    let head = fixture.commit("config");

    let block = fixture.block(&head).expect("a block");
    assert_eq!(block.json["status"], "partial");
    assert!(
        block.json["reason"].as_str().unwrap().contains("tsconfig"),
        "{}",
        block.json
    );
}

#[test]
fn a_changed_data_file_lists_the_tests_that_read_it_and_the_tests_of_its_readers() {
    let fixture = Fixture::new();
    fixture.write("config/budgets.json", "{\"a\": 1}\n");
    fixture.write(
        "scripts/check.mjs",
        "import fs from 'node:fs';\nexport const load = () => fs.readFileSync('config/budgets.json');\n",
    );
    fixture.write(
        "scripts/check.test.mjs",
        "import { load } from './check.mjs';\n",
    );
    fixture.write(
        "ui/perf.test.tsx",
        "import fs from 'node:fs';\nfs.readFileSync('config/budgets.json');\n",
    );
    fixture.publish_main("main");
    fixture.write("config/budgets.json", "{\"a\": 2}\n");
    let head = fixture.commit("change the budgets");

    let block = fixture.block(&head).expect("a block");
    let file = entry(&block, "config/budgets.json");
    assert_eq!(
        paths(&file["tests"]),
        vec!["ui/perf.test.tsx", "scripts/check.test.mjs"]
    );
    assert_eq!(paths(&file["importers"]), vec!["scripts/check.mjs"]);
    assert_eq!(
        block.tests,
        vec!["ui/perf.test.tsx", "scripts/check.test.mjs"]
    );
    assert_eq!(block.tests_reached, vec!["data", "data_2hop"]);
    assert_eq!(file["tests"]["reached"], json!(["data", "data_2hop"]));
    assert_eq!(block.json["tests_union"]["by_reach"]["data"], 1);
    assert_eq!(block.json["tests_union"]["by_reach"]["data_2hop"], 1);
    assert!(
        block
            .lines
            .iter()
            .any(|line| line.contains("via data files: 2 tests (top: ui/perf.test.tsx")),
        "{:?}",
        block.lines
    );
    // Data-reached tests never take the per-file "tests:" line.
    assert!(
        !block.lines.iter().any(|line| line.contains("tests: ")),
        "{:?}",
        block.lines
    );
    assert_eq!(block.json["unsupported_changed"]["count"], 0);
}

#[test]
fn a_config_wide_change_is_a_marker_with_a_scope_not_a_list_of_tests() {
    let fixture = Fixture::new();
    fixture.write("apps/web/package.json", "{\"name\": \"web\"}\n");
    fixture.write("apps/web/vitest.config.ts", "export default {};\n");
    for number in 0..30 {
        fixture.write(&format!("apps/web/src/c{number}.test.ts"), "export {};\n");
    }
    fixture.write("apps/other/src/x.test.ts", "export {};\n");
    fixture.publish_main("main");
    fixture.write(
        "apps/web/package.json",
        "{\"name\": \"web\", \"dependencies\": {\"x\": \"1\"}}\n",
    );
    let head = fixture.commit("add a dependency");

    let block = fixture.block(&head).expect("a block");
    let scope = &block.json["scope_wide"][0];
    assert_eq!(scope["file"], "apps/web/package.json");
    assert_eq!(scope["scope"], "apps/web");
    assert_eq!(scope["kind"], "package_manifest");
    assert_eq!(scope["tests_in_scope"], 30);
    assert!(block.tests.is_empty(), "{:?}", block.tests);
    assert!(
        block.lines.iter().any(|line| line.contains("Scope-wide")
            && line.contains("30")
            && line.contains("apps/web")),
        "{:?}",
        block.lines
    );
}

#[test]
fn a_deleted_data_file_that_is_still_read_warns_as_read_not_imported() {
    let fixture = Fixture::new();
    fixture.write("config/d.json", "{}\n");
    fixture.write(
        "scripts/load.mjs",
        "import fs from 'node:fs';\nexport const d = fs.readFileSync('config/d.json');\n",
    );
    fixture.publish_main("main");
    fixture.remove("config/d.json");
    let head = fixture.commit("delete the data file");

    let block = fixture.block(&head).expect("a block");
    let file = entry(&block, "config/d.json");
    assert_eq!(file["change"], "deleted");
    assert_eq!(paths(&file["still_read_by"]), vec!["scripts/load.mjs"]);
    assert!(file.get("still_imported_by").is_none(), "{file}");
    assert!(
        block
            .lines
            .iter()
            .any(|line| line.contains("is deleted but still read by 1 file")),
        "{:?}",
        block.lines
    );
}

#[test]
fn an_unresolved_data_literal_is_not_a_still_imported_warning() {
    let fixture = Fixture::new();
    fixture.write("src/a.ts", "export const a = 1;\n");
    // `b.ts` names a data file that never existed and imports nothing else.
    fixture.write(
        "src/b.ts",
        "import fs from 'node:fs';\nfs.readFileSync('./never-existed.json');\n",
    );
    fixture.publish_main("main");
    let tree = crate::main_graph::snapshot(&fixture.root(), "HEAD").unwrap();
    let mut reader = CatFile::spawn(&fixture.root()).unwrap();
    let (map, _) = build_import_map(tree, None, &BuildOptions::default(), &mut reader).unwrap();
    let in_diff = HashSet::new();
    // Claim b imported a: with a unresolved data literal as its only
    // unresolved reference it must not count as still importing it.
    let old = HashMap::from([(
        "src/a.ts".to_string(),
        vec![("src/b.ts".to_string(), false)],
    )]);
    assert!(still_importers(&old, &map, "src/a.ts", &in_diff, true, false).is_empty());
    // Read as data, the same unresolved literal does count.
    let old = HashMap::from([("src/a.ts".to_string(), vec![("src/b.ts".to_string(), true)])]);
    assert_eq!(
        still_importers(&old, &map, "src/a.ts", &in_diff, true, true),
        vec!["src/b.ts"]
    );
    assert!(still_importers(&old, &map, "src/a.ts", &in_diff, true, false).is_empty());
}

#[test]
fn a_big_change_stays_inside_the_json_and_line_caps() {
    let fixture = Fixture::new();
    for number in 0..200 {
        fixture.write(
            &format!("src/mod{number}/index.ts"),
            "export const value = 1;\n",
        );
        for test in 0..6 {
            fixture.write(
                &format!("src/mod{number}/very/long/directory/name/to/inflate/the/size/case{test}.test.ts"),
                "import { value } from '../../../../../../../../index';\n",
            );
        }
    }
    fixture.publish_main("main");
    for number in 0..200 {
        fixture.write(
            &format!("src/mod{number}/index.ts"),
            "export const value = 2;\n",
        );
    }
    let head = fixture.commit("touch every module");

    let block = fixture.block(&head).expect("a block");
    let bytes = serde_json::to_vec(&block.json).unwrap().len();
    assert!(bytes <= MAX_JSON_BYTES, "{bytes} bytes");
    assert!(block.lines.len() <= MAX_LINES, "{:?}", block.lines);
    assert_eq!(block.json["changed_files"], 200);
    assert_eq!(block.json["truncated"], true);
}

#[test]
fn no_map_a_missed_deadline_and_a_bad_head_omit_the_block() {
    let fixture = Fixture::new();
    fixture.write("src/a.ts", "export const a = 1;\n");
    let head = fixture.commit("main");
    git(
        &fixture.root(),
        &["update-ref", "refs/remotes/origin/main", &head],
    );
    assert!(fixture.block(&head).is_none(), "no generation yet");

    let fixture = base_repo();
    fixture.write("src/a.ts", "export const a = 2;\n");
    let head = fixture.commit("change");
    let late = for_push_with(
        &fixture.root(),
        &head,
        Some(fixture.graph.path().to_path_buf()),
        Duration::ZERO,
    );
    assert!(late.is_none(), "an expired deadline omits the block");
    let unknown = fixture.block("0000000000000000000000000000000000000001");
    assert!(unknown.is_none(), "an unreadable head is not an error");
}

#[test]
fn printed_paths_cannot_carry_terminal_control_codes() {
    assert_eq!(short("a/b.ts"), "a/b.ts");
    let hostile = short("src/\u{1b}[2J\u{1b}]0;owned\u{7}\r\nx.ts");
    assert!(!hostile.chars().any(char::is_control), "{hostile:?}");
    assert!(hostile.contains("\\u{1b}"), "{hostile}");
    let bidi = short("a\u{2066}\u{200f}\u{200e}\u{202a}\u{2069}\u{202e}");
    for hidden in [
        '\u{202e}', '\u{2066}', '\u{2069}', '\u{200e}', '\u{200f}', '\u{202a}',
    ] {
        assert!(!bidi.contains(hidden), "{bidi:?}");
    }
    assert!(bidi.contains("\\u{202e}"), "{bidi}");
    // And the whole block, for a file whose name holds an escape sequence.
    let fixture = base_repo();
    fixture.write("src/a.ts", "export const a = 2;\n");
    fixture.write("src/\u{1b}[31mevil.test.ts", "import { a } from './a';\n");
    let head = fixture.commit("hostile name");
    let block = fixture.block(&head).expect("a block");
    for line in &block.lines {
        assert!(!line.chars().any(char::is_control), "{line:?}");
    }
}

#[test]
fn a_blob_over_the_parse_limit_is_listed_but_never_read() {
    let fixture = base_repo();
    let big = format!("export const x = 1;\n{}", "// pad\n".repeat(200_000));
    assert!(big.len() as u64 > aethyme_graph_indexer::import_map::MAX_PARSE_BYTES);
    fixture.write("src/big.ts", &big);
    fixture.write("src/a.ts", "export const a = 2;\n");
    let head = fixture.commit("big file");
    let block = fixture.block(&head).expect("a block");
    assert_eq!(block.json["status"], "complete");
    assert_eq!(block.json["overlay_files"], 1, "only a.ts is parsed");
}

#[test]
fn the_union_interleaves_changed_files_by_how_near_each_test_is_to_its_file() {
    let fixture = Fixture::new();
    for name in ["a", "c"] {
        fixture.write(&format!("src/{name}.ts"), "export const x = 1;\n");
    }
    // `a` has two tests, `c` one. By path the union would be m1, m2, n1.
    for (test, source) in [("m1", "a"), ("m2", "a"), ("n1", "c")] {
        fixture.write(
            &format!("src/{test}.test.ts"),
            &format!("import {{ x }} from './{source}';\n"),
        );
    }
    fixture.publish_main("main");
    fixture.write("src/a.ts", "export const x = 2;\n");
    fixture.write("src/c.ts", "export const x = 2;\n");
    let head = fixture.commit("change both");
    let block = fixture.block(&head).expect("a block");
    assert_eq!(
        block.tests,
        ["src/m1.test.ts", "src/n1.test.ts", "src/m2.test.ts"]
    );
}

#[test]
fn a_head_equal_to_the_map_needs_no_overlay() {
    let fixture = base_repo();
    let head = git(&fixture.root(), &["rev-parse", "HEAD"]);
    // Nothing changed against the tracking ref: nothing to report.
    assert!(fixture.block(&head).is_none());
}

/// Offline replay against a real repository: for each `id G H` line of
/// `AETHYME_REPLAY_INPUT`, build the map at G from Git objects, answer for a
/// push of H `AETHYME_REPLAY_REPEATS` times, and write one JSON line per run to
/// `AETHYME_REPLAY_OUT`. Read-only on the repository. Not a gate:
/// `cargo test -p aethyme-broker --lib replay_against_a_repository -- --ignored`.
#[test]
#[ignore = "needs AETHYME_REPLAY_REPO, AETHYME_REPLAY_INPUT and AETHYME_REPLAY_OUT"]
fn replay_against_a_repository() {
    use std::io::Write as _;
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let repo = PathBuf::from(var("AETHYME_REPLAY_REPO"));
    let input = std::fs::read_to_string(var("AETHYME_REPLAY_INPUT")).unwrap();
    let mut out = std::fs::File::create(var("AETHYME_REPLAY_OUT")).unwrap();
    let repeats: usize = std::env::var("AETHYME_REPLAY_REPEATS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(1);
    for line in input.lines().filter(|line| !line.trim().is_empty()) {
        let mut fields = line.split_whitespace();
        let (Some(id), Some(base), Some(head), Some(tracking)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        // The fetched default branch as it was when the head was pushed.
        git(&repo, &["update-ref", "refs/remotes/origin/main", tracking]);
        // `AETHYME_REPLAY_GRAPH_DIR` keeps each pair's map between runs, so a
        // later run measures the push alone (peak memory included).
        let kept = std::env::var("AETHYME_REPLAY_GRAPH_DIR")
            .ok()
            .map(|dir| PathBuf::from(dir).join(id));
        let owned;
        let graph_path: PathBuf = match &kept {
            Some(path) => {
                std::fs::create_dir_all(path).unwrap();
                path.clone()
            }
            None => {
                owned = tempfile::tempdir().unwrap();
                owned.path().to_path_buf()
            }
        };
        if kept.is_some() && graph_path.join("CURRENT").exists() {
            replay_pushes(&repo, id, base, head, &graph_path, 0, repeats, &mut out);
            continue;
        }
        let built = Instant::now();
        let tree = snapshot(&repo, base).unwrap();
        let mut reader = CatFile::spawn(&repo).unwrap();
        let (map, stats) =
            build_import_map(tree, None, &BuildOptions::default(), &mut reader).unwrap();
        drop(reader);
        let build_ms = built.elapsed().as_millis() as u64;
        // Optionally list every data-file edge of the first map, to judge them.
        if let Ok(path) = std::env::var("AETHYME_REPLAY_DATA_EDGES")
            && !std::path::Path::new(&path).exists()
        {
            let mut lines = String::new();
            for file in &map.files {
                for reference in &file.refs {
                    for target in &reference.targets {
                        if reference.kind == aethyme_graph_storage::main_graph::EdgeKind::DataRef {
                            lines.push_str(&format!(
                                "{}\t{}\t{}\t{:?}\n",
                                file.path,
                                reference.spec,
                                map.files[*target as usize].path,
                                file.class
                            ));
                        }
                    }
                }
            }
            std::fs::write(path, lines).unwrap();
        }
        let meta = MainGraphMeta {
            schema: MAIN_GRAPH_SCHEMA_VERSION,
            commit: base.to_string(),
            tracking_ref: "origin/main".into(),
            built_at_ms: 1,
            engine_version: "replay".into(),
            files: stats.files,
            parsed_files: stats.parsed_files,
            edges: stats.edges,
            unresolved_local: stats.unresolved_local,
            incremental: false,
            base_commit: None,
            files_reparsed: stats.files_reparsed,
            incremental_chain: 0,
            last_full_build_ms: 1,
            phases_ms: Default::default(),
            coverage: Default::default(),
        };
        publish_generation(&graph_path, &meta, &map).unwrap();
        // Optionally dump the base map's related answer for every changed path,
        // with each file's fan-in, to analyse false positives offline.
        if let Ok(path) = std::env::var("AETHYME_REPLAY_RELATED_DUMP") {
            let mut fan_in = vec![(0_u32, 0_u32); map.files.len()];
            for file in &map.files {
                let mut seen = HashSet::new();
                for reference in &file.refs {
                    for target in &reference.targets {
                        if seen.insert(*target) {
                            let entry = &mut fan_in[*target as usize];
                            if file.class == FileClass::Test {
                                entry.1 += 1;
                            } else {
                                entry.0 += 1;
                            }
                        }
                    }
                }
            }
            let query = map.query();
            let names = std::process::Command::new(real_git())
                .current_dir(&repo)
                .args(["diff", "--name-only", base, head])
                .output()
                .unwrap();
            let mut dump = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .unwrap();
            for changed in String::from_utf8_lossy(&names.stdout).lines() {
                let related = query.related(changed);
                if !related.known {
                    continue;
                }
                let fan = |path: &str| {
                    map.file_index(path)
                        .map(|index| fan_in[index])
                        .unwrap_or_default()
                };
                let hits: Vec<_> = related
                    .tests
                    .iter()
                    .map(|hit| {
                        json!({
                            "path": hit.path, "reason": hit.reason, "via": hit.via,
                            "reached": hit.reached,
                            "via_fan_in": hit.via.as_deref().map(fan),
                        })
                    })
                    .collect();
                writeln!(
                    dump,
                    "{}",
                    json!({"id": id, "changed": changed, "fan_in": fan(changed),
                           "importers": related.importers.len(), "tests": hits})
                )
                .unwrap();
            }
        }
        replay_pushes(
            &repo,
            id,
            base,
            head,
            &graph_path,
            build_ms,
            repeats,
            &mut out,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn replay_pushes(
    repo: &Path,
    id: &str,
    base: &str,
    head: &str,
    graph_path: &Path,
    build_ms: u64,
    repeats: usize,
    out: &mut std::fs::File,
) {
    use std::io::Write as _;
    for run in 0..repeats {
        let recorder = crate::phase_telemetry::Recorder::default();
        let started = Instant::now();
        let answer = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            try_for_push(
                repo,
                head,
                Some(graph_path.to_path_buf()),
                Duration::from_secs(30),
            )
        };
        let (_, span_counts) = recorder.totals();
        let (block, error) = match answer {
            Ok(block) => (block, None),
            Err(reason) => (None, Some(reason)),
        };
        let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
        let row = json!({
            "id": id, "base": base, "head": head, "run": run,
            "build_ms": build_ms, "wall_ms": wall_ms, "error": error,
            "block": block.as_ref().map(|block| &block.json),
            "lines": block.as_ref().map(|block| &block.lines),
            "tests": block.as_ref().map(|block| &block.tests),
            "tests_reached": block.as_ref().map(|block| &block.tests_reached),
            "steps": block.as_ref().map(|block| &block.steps),
            "spans_us": recorder.totals_micros(),
            "span_counts": span_counts,
        });
        writeln!(out, "{row}").unwrap();
    }
}

#[test]
fn a_successful_block_records_its_attachment_and_spans_exactly_once() {
    let fixture = base_repo();
    fixture.write("src/a.ts", "export const a = 2;\n");
    let head = fixture.commit("change a");
    let recorder = crate::phase_telemetry::Recorder::default();
    let block = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        fixture.block(&head).expect("a block")
    };
    assert!(!block.steps.is_empty());
    let attachments = recorder.attachments();
    let attached = attachments
        .get("push_related")
        .unwrap_or_else(|| panic!("no push_related attachment: {attachments:?}"));
    assert_eq!(attached["status"], "complete", "{attached}");
    assert_eq!(attached["changed_files"], 1, "{attached}");
    let (_, counts) = recorder.totals();
    for name in [
        "push_related",
        "push_related_resolve",
        "push_related_load",
        "push_related_query",
        "push_related_render",
    ] {
        assert_eq!(counts.get(name), Some(&1), "{name}: {counts:?}");
    }
    assert!(
        counts.keys().any(|name| name.contains("git")),
        "the worker's git children are counted: {counts:?}"
    );
}
