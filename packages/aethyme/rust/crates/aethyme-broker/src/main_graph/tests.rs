use super::*;
use aethyme_graph_storage::main_graph::{MAIN_GRAPH_SCHEMA_VERSION, generation_count};

struct Fixture {
    repo: tempfile::TempDir,
    graph: tempfile::TempDir,
}

fn git(root: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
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

    /// Commit everything and point the tracking ref at it, as a fetch would.
    fn commit(&self, message: &str) -> String {
        git(&self.root(), &["add", "-A"]);
        git(&self.root(), &["commit", "-q", "-m", message]);
        let head = git(&self.root(), &["rev-parse", "HEAD"]);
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
        head
    }

    fn locator(&self) -> Locator {
        locate_in(&self.root(), Some(self.graph.path().to_path_buf())).unwrap()
    }

    fn build(&self, request: BuildRequest) -> BuildReport {
        build_with(&self.locator(), request, &mut |_| Ok(None), false).unwrap()
    }
}

#[test]
fn builds_from_git_objects_and_ignores_the_working_tree() {
    let fixture = Fixture::new();
    fixture.write("src/a.ts", "export const a = 1;\n");
    fixture.write("src/b.ts", "import { a } from './a';\n");
    fixture.write("src/b.test.ts", "import { a } from './a';\n");
    let head = fixture.commit("one");
    // Uncommitted edits and deletions must not reach the map.
    fixture.write("src/c.ts", "import { a } from './a';\n");
    std::fs::remove_file(fixture.root().join("src/b.ts")).unwrap();
    fixture.write("src/a.ts", "export const changed = 1;\n");

    let report = fixture.build(BuildRequest::default());
    assert_eq!(report.outcome, Outcome::Built, "{report:?}");
    assert_eq!(report.commit.as_deref(), Some(head.as_str()));
    assert!(!report.incremental);

    let loaded = load_main_graph_at(&fixture.locator()).unwrap();
    let related = loaded.map.query().related("src/a.ts");
    let importers: Vec<&str> = related
        .importers
        .iter()
        .map(|hit| hit.path.as_str())
        .collect();
    assert_eq!(
        importers,
        vec!["src/b.ts"],
        "the deleted-on-disk file is still in main"
    );
    assert!(loaded.map.file_index("src/c.ts").is_none());
    assert_eq!(loaded.commits_behind, Some(0));
    assert!(
        label(&loaded).starts_with("as of main@"),
        "{}",
        label(&loaded)
    );
    assert!(label(&loaded).ends_with("0 commits behind origin/main"));
}

#[test]
fn a_moved_tracking_ref_builds_incrementally_and_matches_a_full_build() {
    let fixture = Fixture::new();
    fixture.write("src/a.ts", "export const a = 1;\n");
    fixture.write("src/b.ts", "import { a } from './a';\n");
    fixture.commit("one");
    assert_eq!(
        fixture.build(BuildRequest::default()).outcome,
        Outcome::Built
    );

    fixture.write("src/c.ts", "import { a } from './a';\n");
    let second = fixture.commit("two");
    // Past the throttle: force, as the clock cannot be moved.
    let report = fixture.build(BuildRequest {
        force: true,
        full: false,
    });
    assert_eq!(report.outcome, Outcome::Built);
    assert!(report.incremental, "{report:?}");
    assert_eq!(report.files_reparsed, 1, "only the new file is read");
    let incremental = load_main_graph_at(&fixture.locator()).unwrap();
    assert_eq!(incremental.graph.meta.commit, second);
    assert!(incremental.graph.meta.base_commit.is_some());

    let full = fixture.build(BuildRequest {
        force: true,
        full: true,
    });
    assert!(!full.incremental);
    let rebuilt = load_main_graph_at(&fixture.locator()).unwrap();
    assert!(
        !rebuilt.graph.meta.incremental,
        "CURRENT now serves the full build, not the incremental one"
    );
    assert_eq!(rebuilt.map, incremental.map, "incremental and full agree");
    assert!(generation_count(&fixture.locator().root) <= 2);
}

#[test]
fn an_unchanged_tracking_ref_is_up_to_date_and_a_recent_build_is_throttled() {
    let fixture = Fixture::new();
    fixture.write("a.py", "x = 1\n");
    fixture.commit("one");
    assert_eq!(
        fixture.build(BuildRequest::default()).outcome,
        Outcome::Built
    );
    assert_eq!(
        fixture.build(BuildRequest::default()).outcome,
        Outcome::UpToDate
    );
    fixture.write("b.py", "import a\n");
    fixture.commit("two");
    assert_eq!(
        fixture.build(BuildRequest::default()).outcome,
        Outcome::Throttled
    );
    let locator = fixture.locator();
    assert_eq!(
        plan(&locator, crate::clock::epoch_ms(), false),
        Decision::Throttled
    );
    // Ten minutes later it is due.
    let later = crate::clock::epoch_ms() + 11 * 60 * 1000;
    assert_eq!(plan(&locator, later, false), Decision::Build);
}

#[test]
fn refused_capacity_skips_without_touching_current_and_keeps_the_request() {
    let fixture = Fixture::new();
    fixture.write("a.py", "x = 1\n");
    fixture.commit("one");
    let report = build_with(
        &fixture.locator(),
        BuildRequest::default(),
        &mut |_| Err("pool full".to_string()),
        false,
    )
    .unwrap();
    assert_eq!(report.outcome, Outcome::SkippedCapacity);
    assert!(load_main_graph_at(&fixture.locator()).is_none());
    let state = load_state(&fixture.locator().root);
    assert_eq!(state.last_skip.as_deref(), Some("pool full"));
    assert_eq!(state.failures, 0, "a skip is not a failure");
    assert_eq!(
        plan(&fixture.locator(), crate::clock::epoch_ms(), false),
        Decision::Build
    );
}

#[test]
fn a_failed_build_keeps_the_last_good_generation_and_backs_off() {
    let fixture = Fixture::new();
    fixture.write("a.py", "x = 1\n");
    let first = fixture.commit("one");
    assert_eq!(
        fixture.build(BuildRequest::default()).outcome,
        Outcome::Built
    );

    fixture.write("b.py", "import a\n");
    fixture.commit("two");
    // Remove the new blob so reading it fails.
    let blob = git(&fixture.root(), &["rev-parse", "HEAD:b.py"]);
    let object = fixture
        .root()
        .join(".git/objects")
        .join(&blob[..2])
        .join(&blob[2..]);
    std::fs::set_permissions(&object, std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap();
    std::fs::remove_file(object).unwrap();

    let report = fixture.build(BuildRequest {
        force: true,
        full: false,
    });
    assert_eq!(report.outcome, Outcome::Failed, "{report:?}");
    let current = load_main_graph_at(&fixture.locator()).unwrap();
    assert_eq!(
        current.graph.meta.commit, first,
        "the last good build still serves"
    );
    let state = load_state(&fixture.locator().root);
    assert_eq!(state.failures, 1);
    assert!(state.last_error.is_some());
    assert_eq!(
        plan(&fixture.locator(), crate::clock::epoch_ms(), false),
        Decision::Backoff
    );
}

#[test]
fn a_busy_lane_is_reported_not_queued() {
    let fixture = Fixture::new();
    fixture.write("a.py", "x = 1\n");
    fixture.commit("one");
    let locator = fixture.locator();
    std::fs::create_dir_all(&locator.root).unwrap();
    let held = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(locator.root.join(LOCK_FILE))
        .unwrap();
    let _lock = crate::file_lock::ExclusiveFileLock::try_acquire(held)
        .unwrap()
        .unwrap();
    let report = build_with(&locator, BuildRequest::default(), &mut |_| Ok(None), false).unwrap();
    assert_eq!(report.outcome, Outcome::Busy);
}

#[test]
fn related_report_names_the_map_it_answers_from() {
    let fixture = Fixture::new();
    fixture.write("pkg/a.py", "x = 1\n");
    fixture.write("pkg/__init__.py", "");
    fixture.write("pkg/test_a.py", "from pkg import a\n");
    fixture.commit("one");
    fixture.build(BuildRequest::default());
    let loaded = load_main_graph_at(&fixture.locator()).unwrap();
    assert_eq!(loaded.map.query().related("pkg/a.py").tests.len(), 1);
    fixture.write("later.py", "y = 2\n");
    fixture.commit("two");
    let loaded = load_main_graph_at(&fixture.locator()).unwrap();
    assert_eq!(loaded.commits_behind, Some(1));
    assert!(
        label(&loaded).ends_with("1 commit behind origin/main"),
        "{}",
        label(&loaded)
    );
}

fn load_main_graph_at(locator: &Locator) -> Option<LoadedMainGraph> {
    let located = locate_in(&locator.main_root, Some(locator.root.clone())).unwrap();
    load_for(located).unwrap()
}

#[test]
fn an_attempt_is_recorded_as_a_failure_before_extraction_starts() {
    let fixture = Fixture::new();
    fixture.write("a.py", "x = 1\n");
    fixture.commit("one");
    let locator = fixture.locator();
    std::fs::create_dir_all(&locator.root).unwrap();
    let state = MainGraphState {
        last_attempt_ms: crate::clock::epoch_ms(),
        ..MainGraphState::default()
    };
    let written = record_attempt(&locator.root, &state);
    assert_eq!(written.failures, 1);
    assert!(written.next_attempt_ms > state.last_attempt_ms);
    // What a crashed build leaves behind: the next tick backs off.
    assert_eq!(load_state(&locator.root), written);
    assert_eq!(
        plan(&locator, crate::clock::epoch_ms(), false),
        Decision::Backoff
    );
}

#[test]
fn a_forced_rebuild_at_the_same_commit_replaces_what_is_served() {
    let fixture = Fixture::new();
    fixture.write("a.py", "x = 1\n");
    let commit = fixture.commit("one");
    assert_eq!(
        fixture.build(BuildRequest::default()).outcome,
        Outcome::Built
    );
    let before = load_main_graph_at(&fixture.locator()).unwrap();
    assert!(before.graph.meta.built_at_ms > 0);
    std::thread::sleep(std::time::Duration::from_millis(5));
    let again = fixture.build(BuildRequest {
        force: true,
        full: true,
    });
    assert_eq!(again.outcome, Outcome::Built);
    let after = load_main_graph_at(&fixture.locator()).unwrap();
    assert_eq!(after.graph.meta.commit, commit);
    assert!(
        after.graph.meta.built_at_ms > before.graph.meta.built_at_ms,
        "the forced build's bytes are the ones served"
    );
}

#[test]
fn a_build_recovers_a_missing_current_at_the_same_commit() {
    let fixture = Fixture::new();
    fixture.write("a.py", "x = 1\n");
    let commit = fixture.commit("one");
    assert_eq!(
        fixture.build(BuildRequest::default()).outcome,
        Outcome::Built
    );
    std::fs::remove_file(fixture.locator().root.join("CURRENT")).unwrap();
    assert!(load_main_graph_at(&fixture.locator()).is_none());
    let report = fixture.build(BuildRequest {
        force: true,
        full: false,
    });
    assert_eq!(report.outcome, Outcome::Built, "{report:?}");
    let served = load_main_graph_at(&fixture.locator()).expect("CURRENT is back");
    assert_eq!(served.graph.meta.commit, commit);
}

#[test]
fn a_store_whose_current_names_an_older_schema_is_never_read_and_is_rebuilt() {
    let fixture = Fixture::new();
    fixture.write("src/a.ts", "export const a = 1;\n");
    let commit = fixture.commit("one");
    assert_eq!(
        fixture.build(BuildRequest::default()).outcome,
        Outcome::Built
    );
    let root = fixture.locator().root;
    // Turn what was built into a complete, well-formed generation of schema 1.
    let current = std::fs::read_to_string(root.join("CURRENT")).unwrap();
    let current = current.trim();
    assert!(
        current.ends_with(&format!("-s{MAIN_GRAPH_SCHEMA_VERSION}")),
        "{current}"
    );
    let old_name = format!("gen-{commit}-s1");
    std::fs::rename(root.join(current), root.join(&old_name)).unwrap();
    let meta_path = root.join(&old_name).join("meta.json");
    let mut meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&meta_path).unwrap()).unwrap();
    meta["schema"] = serde_json::json!(1);
    std::fs::write(&meta_path, serde_json::to_vec(&meta).unwrap()).unwrap();
    std::fs::write(root.join("CURRENT"), format!("{old_name}\n")).unwrap();

    // The older generation is never served as current.
    assert!(
        load_main_graph_at(&fixture.locator()).is_none(),
        "a schema 1 generation was read as the current schema"
    );
    // The next build starts from nothing (a full build), then serves the current schema.
    let report = fixture.build(BuildRequest {
        force: true,
        full: false,
    });
    assert_eq!(report.outcome, Outcome::Built, "{report:?}");
    assert!(!report.incremental, "{report:?}");
    let served = load_main_graph_at(&fixture.locator()).expect("a current generation");
    assert_eq!(served.graph.meta.schema, MAIN_GRAPH_SCHEMA_VERSION);
    // The fixture's schema 1 generation must predate the current schema.
    const { assert!(MAIN_GRAPH_SCHEMA_VERSION > 1) };
    assert!(
        served
            .graph
            .dir
            .to_string_lossy()
            .ends_with(&format!("-s{MAIN_GRAPH_SCHEMA_VERSION}")),
        "{:?}",
        served.graph.dir
    );
}

#[test]
fn printable_paths_escape_control_and_bidirectional_characters() {
    assert_eq!(printable_path("src/a.ts"), "src/a.ts");
    assert_eq!(printable_path("a\u{1b}[2Jb\nc"), "a\\u{1b}[2Jb\\nc");
    assert_eq!(printable_path("a\u{202e}txt.exe"), "a\\u{202e}txt.exe");
    assert_eq!(
        printable_path("x\u{200b}y\u{2066}z\u{feff}"),
        "x\\u{200b}y\\u{2066}z\\u{feff}"
    );
    assert_eq!(printable_path("naïve/日本.ts"), "naïve/日本.ts");
}
