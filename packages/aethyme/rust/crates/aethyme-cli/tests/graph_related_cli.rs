//! `aethyme graph related`: the default branch's import map, in text and JSON.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aethyme_testkit::{aethyme_bin, tmp_dir};

fn isolated(program: impl AsRef<std::ffi::OsStr>, root: &Path, repo: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .current_dir(repo)
        .env_remove("AETHYME_ROOT")
        .env_remove("AETHYME_BROKER_DB")
        .env("HOME", root)
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("AETHYME_HOST_STATE_DIR", root.join("host-state"))
        .env("AETHYME_MAIN_GRAPH_DIR", root.join("main-graph"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    command
}

struct Fixture {
    temporary: tempfile::TempDir,
    repo: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temporary = tmp_dir();
        let repo = temporary.path().join("repo");
        fs::create_dir(&repo).unwrap();
        let fixture = Self { temporary, repo };
        fixture.git(&["init", "-q", "-b", "main"]);
        fixture
    }

    fn git(&self, args: &[&str]) -> String {
        let output = isolated("git", self.temporary.path(), &self.repo)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    fn write(&self, path: &str, content: &str) {
        let path = self.repo.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    /// Commit everything and point the tracking ref at it, as a fetch would.
    fn publish(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", message]);
        let head = self.git(&["rev-parse", "HEAD"]);
        self.git(&["update-ref", "refs/remotes/origin/main", &head]);
        self.git(&[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ]);
    }

    /// The map is keyed by the repository's identity marker, which the first
    /// session start writes.
    fn register(&self) {
        let head = self.git(&["rev-parse", "HEAD"]);
        let (code, stdout, stderr) = self.run(&[
            "broker",
            "start",
            "--task",
            "read the map",
            "--short-name",
            "map",
            // There is no real remote to fetch from.
            "--base",
            &head,
        ]);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
    }

    /// Run `aethyme`: exit code, stdout, stderr.
    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let output = isolated(aethyme_bin(), self.temporary.path(), &self.repo)
            .args(args)
            .output()
            .unwrap();
        (
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }
}

#[test]
fn malformed_related_requests_exit_with_usage() {
    let fixture = Fixture::new();
    let cases: [(&[&str], &str); 3] = [
        (
            &["graph", "related"],
            "graph related needs at least one path",
        ),
        (&["graph", "related", "--nope"], "unknown flag --nope"),
        (
            &["graph", "related", "a.py", "--repo"],
            "--repo requires a path",
        ),
    ];
    for (args, message) in cases {
        let (code, _, stderr) = fixture.run(args);
        assert_eq!(code, 2, "{args:?}: {stderr}");
        assert!(stderr.contains(message), "{args:?}: {stderr}");
    }
    let outside = tmp_dir();
    let (code, _, stderr) = fixture.run(&[
        "graph",
        "related",
        "a.py",
        "--repo",
        outside.path().to_str().unwrap(),
    ]);
    assert_eq!(code, 1, "{stderr}");
}

#[test]
fn a_repository_without_a_map_says_how_one_gets_built() {
    let fixture = Fixture::new();
    fixture.write("a.py", "x = 1\n");
    fixture.publish("one");
    fixture.register();
    let (code, stdout, stderr) = fixture.run(&["graph", "related", "a.py"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stdout.starts_with("Main import map unavailable: no main import map"),
        "{stdout}"
    );
}

#[test]
fn importers_tests_and_docs_are_listed_and_capped() {
    let fixture = Fixture::new();
    fixture.write("pkg/__init__.py", "");
    fixture.write("pkg/core.py", "def answer():\n    return 1\n");
    for index in 0..10 {
        fixture.write(
            &format!("pkg/user_{index}.py"),
            "from pkg.core import answer\n",
        );
    }
    fixture.write("tests/test_core.py", "from pkg.core import answer\n");
    fixture.write("tests/conftest.py", "import pytest\n");
    fixture.write("docs/core.md", "See `pkg/core.py`.\n");
    fixture.publish("one");
    fixture.register();
    let (code, stdout, stderr) = fixture.run(&["broker", "advanced", "main-graph", "build"]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");

    let (code, stdout, stderr) = fixture.run(&[
        "graph",
        "related",
        "pkg/core.py",
        "tests/conftest.py",
        "absent.py",
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.starts_with("Related files, "), "{stdout}");
    assert!(
        stdout.contains("  pkg/core.py: 11 importer(s), 1 test(s), 1 doc(s)")
            || stdout.contains("  pkg/core.py: 10 importer(s), 1 test(s), 1 doc(s)"),
        "{stdout}"
    );
    assert!(stdout.contains(" more; --json lists all)"), "{stdout}");
    assert!(stdout.contains("    tests: tests/test_core.py"), "{stdout}");
    assert!(stdout.contains("    docs: docs/core.md"), "{stdout}");
    assert!(
        stdout.contains("    scope-wide: tests/conftest.py"),
        "{stdout}"
    );
    assert!(stdout.contains("  absent.py: not in the map"), "{stdout}");

    let (code, stdout, _) = fixture.run(&["graph", "related", "pkg/core.py", "--json"]);
    assert_eq!(code, 0);
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["status"], "complete");
    assert_eq!(report["commits_behind"], 0);
    let (code, stdout, _) = fixture.run(&["graph", "related", "--help"]);
    assert_eq!(code, 0);
    assert!(
        stdout.starts_with("usage: aethyme graph related"),
        "{stdout}"
    );
}
