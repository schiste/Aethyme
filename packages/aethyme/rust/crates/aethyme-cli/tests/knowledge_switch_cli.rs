#![cfg(unix)]
//! `[knowledge] enabled` end to end: which gates the repository setting opens.
use std::path::Path;
use std::process::{Command, Stdio};

fn repository(config: Option<&str>) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let init = Command::new("git")
        .current_dir(dir.path())
        .args(["init", "-q", "-b", "main"])
        .status()
        .unwrap();
    assert!(init.success());
    if let Some(config) = config {
        std::fs::create_dir(dir.path().join(".aethyme")).unwrap();
        std::fs::write(dir.path().join(".aethyme/config.toml"), config).unwrap();
    }
    dir
}

/// One `capabilities` request with only the given knowledge variables set.
fn capabilities(root: &Path, variables: &[(&str, &str)]) -> serde_json::Value {
    let mut command = Command::new(env!("CARGO_BIN_EXE_aethyme"));
    command
        .current_dir(root)
        .args(["knowledge", "request", "--allow-write"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("AETHYME_KNOWLEDGE_") {
            command.env_remove(name);
        }
    }
    command.envs(variables.iter().copied());
    let mut child = command.spawn().unwrap();
    std::io::Write::write_all(
        &mut child.stdin.take().unwrap(),
        b"{\"schema_version\":1,\"operation\":\"capabilities\"}\n",
    )
    .unwrap();
    serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap()
}

#[test]
fn the_setting_and_the_variable_decide_reading() {
    let absent = repository(None);
    let enabled = repository(Some("[knowledge]\nenabled = true\n"));
    let malformed = repository(Some("[knowledge]\nenabled = \"yes\"\n"));
    let status = |dir: &tempfile::TempDir, variables: &[(&str, &str)]| {
        capabilities(dir.path(), variables)["status"].clone()
    };
    assert_eq!(status(&absent, &[]), "unavailable");
    assert_eq!(status(&malformed, &[]), "unavailable");
    assert_eq!(status(&enabled, &[]), "ok");
    assert_eq!(status(&absent, &[("AETHYME_KNOWLEDGE_K6", "1")]), "ok");
    assert_eq!(
        status(&enabled, &[("AETHYME_KNOWLEDGE_K6", "0")]),
        "unavailable"
    );
}

#[test]
fn the_setting_grants_no_write_or_approval() {
    let enabled = repository(Some("[knowledge]\nenabled = true\n"));
    let writable = |variables: &[(&str, &str)]| {
        let reply = capabilities(enabled.path(), variables);
        reply["result"]["write_authorized"].as_bool().unwrap()
    };
    assert!(!writable(&[]));
    assert!(!writable(&[("AETHYME_KNOWLEDGE_K2", "1")]));
    assert!(writable(&[
        ("AETHYME_KNOWLEDGE_K2", "1"),
        ("AETHYME_KNOWLEDGE_K6", "1"),
    ]));
    let ask = Command::new(env!("CARGO_BIN_EXE_aethyme"))
        .current_dir(enabled.path())
        .env_remove("AETHYME_KNOWLEDGE_K6")
        .args(["knowledge", "ask", "decision_one"])
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&ask.stdout).unwrap();
    assert_eq!(reply["status"], "unavailable");
}
