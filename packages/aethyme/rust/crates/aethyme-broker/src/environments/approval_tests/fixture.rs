//! A repository with an environments file, and its own host state.

use std::path::PathBuf;
use std::process::Command;

pub(super) struct Fixture {
    pub(super) temp: tempfile::TempDir,
    pub(super) repo: PathBuf,
}

/// The file: a process component whose every hook leaves a line.
pub(super) const STACK: &str = r#"
schema = 1
[[profiles]]
name = "p"
[[profiles.components]]
name = "api"
runtime = "process"
env = { RAN = "@RAN@" }
start = 'echo start >> "$RAN"; exec sleep 300'
stop = 'echo stop >> "$RAN"'
health = { command = 'grep -q start "$RAN"', timeout_seconds = 5, interval_ms = 50 }
destroy = 'echo destroy >> "$RAN"'
"#;

/// The same, as a template built ahead of need and as a shared environment.
pub(super) const BACKGROUND: &str = r#"
schema = 1
[[profiles]]
name = "p"
[[profiles.components]]
name = "db"
runtime = "hooks"
env = { RAN = "@RAN@" }
provision = 'echo provision >> "$RAN"'
destroy = 'echo destroy >> "$RAN"'
template = 'echo template >> "$RAN"'
template_destroy = 'true'
template_inputs = ["db/**"]

[[prebuild]]
name = "db"
profile = "p"
component = "db"

[[shared]]
name = "base"
profile = "p"
ref = "default_branch"
"#;

pub(super) const REQUIRED: &str = "[environments]\nrequire_approval = true\n";

impl Fixture {
    pub(super) fn new(environments: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(repo.join("db")).unwrap();
        std::fs::write(repo.join("db/schema.sql"), "one\n").unwrap();
        let repo = repo.canonicalize().unwrap();
        let fixture = Self { temp, repo };
        fixture.git(&["init", "-q", "-b", "main"]);
        fixture.commit(".aethyme/environments.toml", environments);
        fixture
    }

    pub(super) fn git(&self, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(&self.repo)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
    }

    /// Write `text` (`@RAN@` is the fixture's `ran` file) and commit it.
    pub(super) fn commit(&self, path: &str, text: &str) {
        let path = self.repo.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let ran = self.temp.path().join("ran");
        std::fs::write(&path, text.replace("@RAN@", &ran.to_string_lossy())).unwrap();
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", "change"]);
    }

    /// What the hooks wrote so far.
    pub(super) fn ran(&self) -> String {
        std::fs::read_to_string(self.temp.path().join("ran")).unwrap_or_default()
    }
}
