//! `aethyme deploy`: refusals, graph enrollment and the warnings it prints.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aethyme_testkit::{aethyme_bin, tmp_dir};

struct Fixture {
    _temporary: tempfile::TempDir,
    home: PathBuf,
    repo: PathBuf,
}

/// Start `program` with a private home and no inherited Git or broker state.
fn isolated(program: impl AsRef<std::ffi::OsStr>, home: &Path, cwd: &Path) -> Command {
    let mut command = Command::new(program);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    command
        .current_dir(cwd)
        .env_remove("AETHYME_ROOT")
        .env_remove("AETHYME_BROKER_DB")
        .env_remove("AETHYME_WORKTREE_ROOT")
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("AETHYME_HOST_STATE_DIR", home.join("host-state"))
        .env("GIT_CONFIG_GLOBAL", home.join("gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1");
    command
}

impl Fixture {
    fn new() -> Self {
        let temporary = tmp_dir();
        let home = temporary.path().join("home");
        let repo = temporary.path().join("repo");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&repo).unwrap();
        fs::write(
            home.join("gitconfig"),
            "[user]\nname = Aethyme Test\nemail = test@example.invalid\n",
        )
        .unwrap();
        let fixture = Self {
            _temporary: temporary,
            home,
            repo,
        };
        fixture.git(&["init", "-q", "-b", "main"]);
        fixture.git(&["commit", "-q", "--allow-empty", "-m", "initial"]);
        fixture
    }

    fn git(&self, args: &[&str]) {
        let output = isolated("git", &self.home, &self.repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Run `aethyme` in the repository: exit code, stdout, stderr.
    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let output = isolated(aethyme_bin(), &self.home, &self.repo)
            .args(args)
            .output()
            .unwrap();
        (
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    fn commit_all(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", message]);
    }
}

#[test]
fn malformed_deploy_arguments_are_refused_before_anything_is_written() {
    let fixture = Fixture::new();
    fs::write(fixture.repo.join("a-file"), "x").unwrap();
    let cases: [(&[&str], &str); 8] = [
        (&["deploy", "--nope"], "unknown option --nope"),
        (&["deploy", "extra"], "unexpected argument extra"),
        (&["deploy", "--repo"], "--repo requires a directory"),
        (
            &["deploy", "--with-graph", "--graph-repository"],
            "--graph-repository requires owner/name",
        ),
        (
            &["deploy", "--graph-repository", "owner/name"],
            "--graph-repository requires --with-graph",
        ),
        (
            &["deploy", "--generated-only", "--local-only"],
            "--generated-only cannot be combined with --local-only or graph options",
        ),
        (&["deploy", "--repo", "a-file"], "a-file is not a directory"),
        (&["deploy", "--repo", "absent"], "resolve absent:"),
    ];
    for (args, message) in cases {
        let (code, _, stderr) = fixture.run(args);
        assert_eq!(code, 2, "{args:?}: {stderr}");
        assert!(stderr.contains(message), "{args:?}: {stderr}");
    }
    let (code, _, stderr) = fixture.run(&["deploy", "--local-only", "--with-graph"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("--with-graph requires canonical deployment"));
    let (code, stdout, _) = fixture.run(&["deploy", "--help"]);
    assert_eq!(code, 0);
    assert!(stdout.contains("aethyme deploy verify"), "{stdout}");
    assert!(!fixture.repo.join(".aethyme").exists());
}

#[test]
fn local_only_activation_needs_the_committed_bridge() {
    let fixture = Fixture::new();
    let (code, _, stderr) = fixture.run(&["deploy", "--local-only"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("requires the committed inert bridge"),
        "{stderr}"
    );
    assert!(!fixture.repo.join(".aethyme/local").exists());

    let (code, _, stderr) = fixture.run(&["deploy", "verify", "--local-only"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains("aethyme deploy verify:"), "{stderr}");
}

#[test]
fn graph_enrollment_derives_the_repository_from_origin_or_refuses() {
    let fixture = Fixture::new();
    let (code, _, stderr) = fixture.run(&["deploy", "--with-graph"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("cannot derive graph repository identity from origin"),
        "{stderr}"
    );
    assert!(!fixture.repo.join(".aethyme/engine-version").exists());

    for invalid in [
        "name-only",
        "https://example.invalid/a",
        "/owner/name",
        "o/na me",
    ] {
        let (code, _, stderr) =
            fixture.run(&["deploy", "--with-graph", "--graph-repository", invalid]);
        assert_eq!(code, 1, "{invalid}: {stderr}");
        assert!(
            stderr.contains("invalid graph repository"),
            "{invalid}: {stderr}"
        );
    }

    fixture.git(&[
        "remote",
        "add",
        "origin",
        "git@github.com:example/widgets.git",
    ]);
    let (code, stdout, stderr) = fixture.run(&["deploy", "--with-graph"]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert!(
        stdout.contains("enabled   graph authority for example/widgets"),
        "{stdout}"
    );
    let config = fs::read_to_string(fixture.repo.join(".aethyme/config.toml")).unwrap();
    assert!(
        config.contains("authority = \"committed_fragments\""),
        "{config}"
    );
    assert!(
        config.contains("repository = \"example/widgets\""),
        "{config}"
    );
    assert_eq!(
        fs::read_to_string(fixture.repo.join(".aethyme/engine-version")).unwrap(),
        format!("{}\n", env!("CARGO_PKG_VERSION"))
    );
    assert!(!fixture.repo.join(".aethyme/graph").exists());
}

#[test]
fn a_yaml_configuration_is_never_rewritten_for_graph_enrollment() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.repo.join(".aethyme")).unwrap();
    let yaml = "# mine\nworktrees: {}\n";
    fs::write(fixture.repo.join(".aethyme/config.yaml"), yaml).unwrap();
    let (code, _, stderr) = fixture.run(&[
        "deploy",
        "--with-graph",
        "--graph-repository",
        "example/widgets",
    ]);
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains("manual_yaml_edit_required"), "{stderr}");
    assert!(stderr.contains("repository: example/widgets"), "{stderr}");
    assert_eq!(
        fs::read_to_string(fixture.repo.join(".aethyme/config.yaml")).unwrap(),
        yaml
    );
    assert!(!fixture.repo.join(".aethyme/engine-version").exists());
}

#[test]
fn deploying_the_primary_checkout_warns_about_a_dead_hooks_path_and_modified_output() {
    let fixture = Fixture::new();
    let (code, stdout, stderr) = fixture.run(&["deploy"]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert!(!stderr.contains("primary checkout and left"), "{stderr}");
    fixture.commit_all("enroll");

    let config = fixture.repo.join(".aethyme/config.toml");
    let edited = fs::read_to_string(&config).unwrap() + "\n# edited\n";
    fs::write(&config, edited).unwrap();
    fixture.git(&["config", "core.hooksPath", "no-such-hooks"]);
    let (code, _, stderr) = fixture.run(&["deploy", "--generated-only"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("generated file(s) modified there"),
        "{stderr}"
    );

    let (code, _, stderr) = fixture.run(&["deploy", "--force"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("no-such-hooks"), "{stderr}");
    assert!(stderr.contains("  fix: "), "{stderr}");
}

#[test]
fn local_only_verification_reports_a_damaged_marker_and_missing_policy() {
    let fixture = Fixture::new();
    let (code, stdout, stderr) = fixture.run(&["deploy", "bridge"]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert!(stdout.contains("Review and commit AGENTS.md"), "{stdout}");
    fixture.commit_all("bridge");
    let (code, stdout, stderr) = fixture.run(&["deploy", "--local-only"]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert!(
        stdout.contains("Local-only Aethyme activation verified"),
        "{stdout}"
    );
    let (code, _, stderr) = fixture.run(&["deploy", "verify", "--local-only"]);
    assert_eq!(code, 0, "{stderr}");

    let marker = fixture.repo.join(".aethyme/local/repository.json");
    let original = fs::read_to_string(&marker).unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&original).unwrap();
    let verify = |message: &str| {
        let (code, _, stderr) = fixture.run(&["deploy", "verify", "--local-only"]);
        assert_eq!(code, 1, "{message}: {stderr}");
        assert!(stderr.contains(message), "{message}: {stderr}");
    };
    value["applied_migrations"] = serde_json::json!([]);
    fs::write(&marker, value.to_string()).unwrap();
    verify("does not record required migration");
    value["schema_version"] = 99.into();
    fs::write(&marker, value.to_string()).unwrap();
    verify("repository schema is 99");
    fs::write(&marker, "not json").unwrap();
    verify("is not a valid repository marker");
    fs::remove_file(&marker).unwrap();
    verify("missing ");
    fs::create_dir(&marker).unwrap();
    verify("aethyme deploy verify:");
    fs::remove_dir(&marker).unwrap();
    fs::write(&marker, original).unwrap();

    fs::remove_file(fixture.repo.join(".aethyme/local/AGENTS.md")).unwrap();
    verify("fail      ");
}

/// Each step of local activation can fail on what the checkout already holds.
/// The command then names the step and never reports the checkout as verified.
#[test]
fn a_local_activation_step_that_fails_is_named_and_not_reported_as_verified() {
    let fixture = Fixture::new();
    let (code, _, stderr) = fixture.run(&["deploy", "bridge"]);
    assert_eq!(code, 0, "{stderr}");
    fixture.commit_all("bridge");
    let activate = |message: &str| {
        let (code, stdout, stderr) = fixture.run(&["deploy", "--local-only"]);
        assert_eq!(code, 1, "{message}: {stdout}\n{stderr}");
        assert!(stderr.contains(message), "{message}: {stderr}");
        assert!(!stdout.contains("activation verified"), "{stdout}");
    };
    let local = fixture.repo.join(".aethyme/local");

    // Local activation must never take over a file the repository tracks.
    fs::create_dir_all(&local).unwrap();
    fs::write(local.join("enabled"), "tracked\n").unwrap();
    fixture.git(&["add", "-f", ".aethyme/local/enabled"]);
    fixture.git(&["commit", "-qm", "track the local marker"]);
    activate("aethyme deploy: ");
    assert_eq!(
        fs::read_to_string(local.join("enabled")).unwrap(),
        "tracked\n"
    );
    fixture.git(&["rm", "-q", ".aethyme/local/enabled"]);
    fixture.git(&["commit", "-qm", "untrack it"]);

    let database = fixture.repo.join(".aethyme/broker.db");
    fs::create_dir_all(&database).unwrap();
    activate("local broker scaffold:");
    fs::remove_dir(&database).unwrap();

    fs::create_dir_all(local.join("AGENTS.md")).unwrap();
    activate("aethyme deploy: ");
    fs::remove_dir(local.join("AGENTS.md")).unwrap();

    fs::create_dir_all(local.join("repository.json")).unwrap();
    activate("write local repository schema marker:");
    fs::remove_dir(local.join("repository.json")).unwrap();

    let (code, stdout, stderr) = fixture.run(&["deploy", "--local-only"]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");

    // A broken agent MCP entry is warned about and does not fail verification.
    fs::write(
        fixture.repo.join(".mcp.json"),
        r#"{"mcpServers":{"gone":{"command":"/no/such/server"}}}"#,
    )
    .unwrap();
    let (code, _, stderr) = fixture.run(&["deploy", "verify", "--local-only"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("warning: MCP server gone"), "{stderr}");
    assert!(stderr.contains("does not exist"), "{stderr}");

    // Git that cannot say what is tracked is a failure, never a pass.
    fs::write(fixture.repo.join(".git/index"), "not an index").unwrap();
    let (code, _, stderr) = fixture.run(&["deploy", "verify", "--local-only"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains("aethyme deploy verify:"), "{stderr}");
}
