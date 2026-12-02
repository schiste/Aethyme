use std::process::Command;
use std::{fs, path::Path};

fn git(cwd: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn top_level_help_names_the_normal_broker_lifecycle() {
    let output = Command::new(env!("CARGO_BIN_EXE_aethyme"))
        .arg("--help")
        .output()
        .expect("run aethyme --help");
    assert!(output.status.success());

    // Explicitly requested help is the command's output: stdout, exit 0.
    let help = String::from_utf8(output.stdout).expect("UTF-8 help");
    for command in [
        "broker start --task <text> --short-name <name>",
        "broker submit --session <id>",
        "broker status",
        "broker finish --session <id>",
        "broker unblock",
        "broker gc plan|apply",
        "broker advanced <verb>",
    ] {
        assert!(help.contains(command), "help omitted {command:?}\n{help}");
    }
    // Still commands (each answers its own --help), but not front-door ones.
    for hidden in ["ai-ready", "autofix"] {
        assert!(!help.contains(hidden), "help lists {hidden:?}\n{help}");
    }
}

#[test]
fn version_banner_exposes_build_revision_commit_and_date() {
    let output = Command::new(env!("CARGO_BIN_EXE_aethyme"))
        .arg("--version")
        .output()
        .expect("run aethyme --version");
    assert!(output.status.success());

    let version = String::from_utf8(output.stdout).expect("UTF-8 version");
    let version = version.trim();
    let revision = version
        .split_once("build_revision=")
        .and_then(|(_, value)| value.split(" build_commit=").next())
        .expect("version must expose build_revision");
    let commit = version
        .split_once("build_commit=")
        .and_then(|(_, value)| value.split(')').next())
        .expect("version must expose build_commit");
    let revision_commit = revision.strip_suffix("-dirty").unwrap_or(revision);
    assert_eq!(
        revision_commit.len(),
        commit.len(),
        "build revision must contain the full commit plus an optional dirty marker: {version}"
    );
    assert_eq!(
        revision_commit, commit,
        "build revision must name the exact commit: {version}"
    );
    assert!(
        commit.len() == 40 || commit.len() == 64,
        "build commit must be a full SHA-1 or SHA-256: {version}"
    );
    assert!(
        commit.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "build commit must be hexadecimal: {version}"
    );
    assert!(
        version.contains("build_date=") && version.ends_with('Z'),
        "version must expose an ISO-8601 UTC build date: {version}"
    );
}

#[test]
fn broker_metrics_routes_through_the_public_aethyme_entrypoint() {
    let repository = tempfile::tempdir().expect("temporary repository");
    git(repository.path(), &["init", "-q", "-b", "main"]);
    git(repository.path(), &["config", "user.name", "Aethyme Test"]);
    git(
        repository.path(),
        &["config", "user.email", "aethyme@example.test"],
    );
    fs::write(repository.path().join("README.md"), "fixture\n").expect("write fixture");
    git(repository.path(), &["add", "README.md"]);
    git(repository.path(), &["commit", "-qm", "initial"]);
    fs::create_dir_all(repository.path().join(".aethyme")).expect("create Aethyme config");
    fs::write(
        repository.path().join(".aethyme/config.toml"),
        "[vcs]\nbackend = 'git'\n",
    )
    .expect("write Aethyme config");

    let output = Command::new(env!("CARGO_BIN_EXE_aethyme"))
        .args(["broker", "metrics", "--window", "24h", "--format", "json"])
        .current_dir(repository.path())
        .env("AETHYME_UPDATE_CHECK", "off")
        .output()
        .expect("run public broker metrics command");
    assert!(
        output.status.success(),
        "public metrics route failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("metrics output is JSON");
    assert_eq!(
        report["optimization"]["schema"],
        "aethyme.broker.optimization-metrics/v1"
    );
    assert_eq!(
        report["optimization"]["throughput"]["sessions_completed"],
        0
    );
}
