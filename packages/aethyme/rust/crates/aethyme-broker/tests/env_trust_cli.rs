//! `broker advanced trust` and environment commands: listed only when the
//! repository requires approval, and approved only by a person at a terminal.

use std::path::Path;
use std::process::{Command, Output, Stdio};

mod common;

const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");
const ESCAPE: &str = "AETHYME_TRUST_NONINTERACTIVE_FOR_TESTS";

/// Run `program` with this test's own host state and no test escape.
fn run(program: &str, host: &Path, repo: &Path, args: &[&str], escape: bool) -> Output {
    let mut command = if program == CLI {
        common::broker_cli(CLI, args)
    } else {
        let mut command = Command::new(program);
        command.args(args);
        command
    };
    command
        .current_dir(repo)
        .env("AETHYME_HOST_STATE_DIR", host)
        .env_remove(ESCAPE)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .stdin(Stdio::null());
    if escape {
        command.env(ESCAPE, "1");
    }
    command.output().unwrap()
}

fn status(host: &Path, repo: &Path) -> serde_json::Value {
    let output = run(
        CLI,
        host,
        repo,
        &["advanced", "trust", "status", "--json"],
        false,
    );
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn environment_commands_are_listed_and_approved_only_when_required() {
    let repo = tempfile::tempdir().unwrap();
    let host = tempfile::tempdir().unwrap();
    let (repo, host) = (
        repo.path().canonicalize().unwrap(),
        host.path().canonicalize().unwrap(),
    );
    std::fs::create_dir_all(repo.join(".aethyme")).unwrap();
    std::fs::write(
        repo.join(".aethyme/environments.toml"),
        "schema = 1\n[[profiles]]\nname = \"p\"\n[[profiles.components]]\nname = \"db\"\n\
         runtime = \"hooks\"\nprovision = \"echo provisioned\"\ndestroy = \"true\"\n",
    )
    .unwrap();
    run("git", &host, &repo, &["init", "-q", "-b", "main"], false);
    run("git", &host, &repo, &["add", "-A"], false);
    run("git", &host, &repo, &["commit", "-qm", "init"], false);

    let off = status(&host, &repo);
    assert_eq!(off["sources"], serde_json::json!([]), "{off}");
    assert_eq!(off["trusted"], true, "{off}");

    std::fs::write(
        repo.join(".aethyme/config.toml"),
        "[environments]\nrequire_approval = true\n",
    )
    .unwrap();
    let on = status(&host, &repo);
    assert_eq!(on["trusted"], false, "{on}");
    assert_eq!(on["sources"][0]["source"], "environments:checkout", "{on}");
    assert!(on.to_string().contains("echo provisioned"), "{on}");

    let refused = run(CLI, &host, &repo, &["advanced", "trust"], false);
    assert_eq!(refused.status.code(), Some(3), "{refused:?}");
    assert_eq!(status(&host, &repo)["trusted"], false);

    let approved = run(CLI, &host, &repo, &["advanced", "trust"], true);
    assert!(approved.status.success(), "{approved:?}");
    assert_eq!(status(&host, &repo)["trusted"], true);
}
