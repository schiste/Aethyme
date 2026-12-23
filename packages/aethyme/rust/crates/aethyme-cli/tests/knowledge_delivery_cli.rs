#![cfg(unix)]
//! The prompt hook end to end with the repository setting and no knowledge
//! variables: a real catalogue, a real session and the built router.
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(root)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

/// The router with `input` on stdin, no inherited knowledge variables and
/// private broker state under `host`.
fn aethyme(host: &Path, cwd: &Path, args: &[&str], grant: &[&str], input: &str) -> String {
    let mut command = Command::new(env!("CARGO_BIN_EXE_aethyme"));
    command
        .current_dir(cwd)
        .args(args)
        .env("AETHYME_WORKTREE_ROOT", host.join("worktrees"))
        .env("AETHYME_HOST_CACHE_DIR", host.join("cache"))
        .env("AETHYME_HOST_STATE_DIR", host.join("host-state"))
        .env("AETHYME_UPDATE_CHECK", "off")
        .env("AETHYME_CHAU7_MCP_BRIDGE", "/__no_chau7_bridge__")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy().into_owned();
        if name.starts_with("AETHYME_KNOWLEDGE_")
            || [
                "AETHYME_REPO",
                "AETHYME_AGENT",
                "AETHYME_BROKER_DB",
                "AETHYME_SESSION_TAB_NAME",
                "AETHYME_CHAU7_TAB_NAME",
            ]
            .contains(&name.as_str())
        {
            command.env_remove(&name);
        }
    }
    command.envs(grant.iter().map(|name| (name, "1")));
    let mut child = command.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "aethyme {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// Publish one public record about the mirror quota and commit it.
fn catalogue(host: &Path, repo: &Path) {
    git(repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join(".gitignore"), "/.aethyme/\n").unwrap();
    std::fs::write(
        repo.join("README.md"),
        "# Mirror\nThe mirror refuses uploads above the quota.\n",
    )
    .unwrap();
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-qm", "source"]);
    let curate = |token: &str, selection: &serde_json::Value| {
        let reply = aethyme(
            host,
            repo,
            &["knowledge", "curate", "--allow-write", "initial", token],
            &["AETHYME_KNOWLEDGE_K6", "AETHYME_KNOWLEDGE_K2"],
            &selection.to_string(),
        );
        serde_json::from_str::<serde_json::Value>(&reply).unwrap()
    };
    let preview = curate(
        "preview",
        &serde_json::json!({"domain":"product","documents":[
            {"slug":"quota","title":"Mirror quota","language":"en",
             "path":"README.md","first":2,"last":2}]}),
    );
    let token = preview["result"]["candidate_revision"].as_str().unwrap();
    curate(token, &preview["result"]["selection"]);
    git(repo, &["add", "-f", ".aethyme/knowledge"]);
    git(repo, &["commit", "-qm", "catalogue"]);
}

#[test]
fn the_setting_alone_delivers_a_matching_record_once() {
    let host = tempfile::tempdir().unwrap();
    let host = host.path().canonicalize().unwrap();
    let repo = host.join("repo");
    std::fs::create_dir_all(host.join("worktrees")).unwrap();
    std::fs::create_dir(&repo).unwrap();
    catalogue(&host, &repo);
    let setting = |enabled: bool| {
        std::fs::write(
            repo.join(".aethyme/config.toml"),
            format!("[knowledge]\nenabled = {enabled}\n"),
        )
        .unwrap();
    };
    setting(false);
    let started = aethyme(
        &host,
        &repo,
        &[
            "broker",
            "start",
            "--task",
            "a chore",
            "--short-name",
            "chore",
            "--json",
        ],
        &[],
        "",
    );
    let started: serde_json::Value = serde_json::from_str(&started).unwrap();
    let worktree = started["worktree_path"]
        .as_str()
        .or_else(|| started["session"]["worktree_path"].as_str())
        .unwrap()
        .to_owned();
    let prompt = |text: &str| {
        aethyme(
            &host,
            Path::new(&worktree),
            &["hook", "UserPromptSubmit", "--repo", &worktree],
            &[],
            &serde_json::json!({ "prompt": text }).to_string(),
        )
    };
    let matching = "explain how the mirror quota refuses large uploads";
    let off = prompt(matching);
    assert!(!off.contains("Repository knowledge"), "{off}");
    setting(true);
    let unrelated = prompt("paint the login button a brighter blue colour");
    assert!(!unrelated.contains("Repository knowledge"), "{unrelated}");
    let first = prompt(matching);
    assert_eq!(
        first.matches("Repository knowledge (").count(),
        1,
        "{first}"
    );
    assert!(first.contains("Mirror quota"), "{first}");
    assert!(
        first.contains("The mirror refuses uploads above the quota."),
        "{first}"
    );
    let repeat = prompt(matching);
    assert!(!repeat.contains("Repository knowledge"), "{repeat}");
}
