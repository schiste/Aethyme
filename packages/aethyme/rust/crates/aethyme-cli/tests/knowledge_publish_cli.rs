//! `aethyme knowledge publish` through the built router, and write help.
use crate::knowledge_delivery_fixture::{Fixture, git};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

const GRANT: [(&str, &str); 2] = [("AETHYME_KNOWLEDGE_K6", "1"), ("AETHYME_KNOWLEDGE_K2", "1")];

pub(crate) fn publish(root: &Path, scratch: &Path, args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_aethyme"))
        .current_dir(root)
        .env_remove("AETHYME_KNOWLEDGE_M0")
        .env("TMPDIR", scratch)
        .envs(GRANT)
        .args(["knowledge", "publish", "--json"])
        .args(args)
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{out:?}"))
}

#[test]
fn previews_confirms_and_leaves_approved_records_alone() {
    let host = tempfile::tempdir().unwrap();
    let base = host.path().canonicalize().unwrap();
    let (main, work, scratch) = (base.join("main"), base.join("work"), base.join("scratch"));
    std::fs::create_dir_all(main.join("docs")).unwrap();
    std::fs::create_dir_all(&scratch).unwrap();
    std::fs::write(main.join("docs/rule.md"), "Builds wait in one queue.\n").unwrap();
    git(&main, &["init", "-q", "-b", "main"]);
    git(&main, &["add", "-A"]);
    git(&main, &["commit", "-qm", "note"]);
    git(&main, &["worktree", "add", "-q", work.to_str().unwrap()]);
    let catalogue = work.join(".aethyme/knowledge");
    std::fs::create_dir_all(&catalogue).unwrap();
    let selection = json!({"domain":"product","documents":[{"slug":"queue",
        "kind":"requirement","title":"Build queue","language":"en",
        "path":"docs/rule.md","first":1,"last":1}]});
    std::fs::write(catalogue.join("selection.json"), selection.to_string()).unwrap();
    let manifest = catalogue.join("manifest.json");

    let refused = publish(&work, &scratch, &[]);
    assert_eq!(refused["status"], "denied", "no --allow-write: {refused}");
    let preview = publish(&work, &scratch, &["--allow-write"]);
    assert_eq!(preview["result"]["preview"], true, "{preview}");
    let excerpt = &preview["result"]["public_excerpts"][0]["edition"];
    assert_eq!(excerpt["body"], "Builds wait in one queue.");
    let digest = preview["result"]["digest"].as_str().unwrap().to_owned();
    let wrong = ["--allow-write", "--confirm", &"0".repeat(32)];
    assert_eq!(publish(&work, &scratch, &wrong)["status"], "stale");
    assert!(!manifest.exists(), "nothing is written before confirmation");

    let confirm = ["--allow-write", "--confirm", &digest];
    let applied = publish(&work, &scratch, &confirm);
    assert_eq!(applied["result"]["preview"], false, "{applied}");
    assert!(manifest.exists());
    let chosen = &applied["result"]["selection"];
    let id = chosen["documents"][0]["id"].as_str().unwrap().to_owned();
    let saved: Value =
        serde_json::from_slice(&std::fs::read(catalogue.join("selection.json")).unwrap()).unwrap();
    assert_eq!(saved["documents"][0]["id"], id.as_str());
    // Without a broker session the clone was made under TMPDIR, and removed.
    let left = std::fs::read_dir(&scratch)
        .unwrap()
        .filter(|entry| {
            let name = entry.as_ref().unwrap().file_name();
            name.to_string_lossy().starts_with("knowledge-publish")
        })
        .count();
    assert_eq!(left, 0);
    let previews = main.join(".git/worktrees/work/aethyme/knowledge-publish");
    let saved = std::fs::read_dir(previews).unwrap().count();
    assert_eq!(saved, 0, "a confirmed preview is removed");

    // The owner approves, then the wording changes under the record.
    let revision = applied["revision"].as_str().unwrap();
    let ids = BTreeSet::from([id.clone()]);
    aethyme_graph_storage::knowledge::approve(&work, revision, &ids).unwrap();
    std::fs::write(work.join("docs/rule.md"), "Builds run at once.\n").unwrap();
    git(&work, &["add", "-f", "docs", ".aethyme/knowledge"]);
    git(&work, &["commit", "-qm", "approved, then edited"]);
    let before = std::fs::read(&manifest).unwrap();
    // Unnamed, the changed record stays as approved.
    let held = publish(&work, &scratch, &["--allow-write"]);
    assert_eq!(held["result"]["needs_decision"][0]["id"], id.as_str());
    assert_eq!(std::fs::read(&manifest).unwrap(), before);
    // Naming it does not get an approved record reworded either.
    let blocked = publish(&work, &scratch, &["--allow-write", "--refresh", &id]);
    assert_eq!(blocked["status"], "blocked", "{blocked}");
    assert_eq!(std::fs::read(&manifest).unwrap(), before);
}

#[test]
fn a_session_publishes_through_its_scratch_and_the_managed_main_checkout_cannot() {
    let fixture = Fixture::new(true);
    let selection = json!({"domain":"extra","documents":[{"slug":"again","title":"Quota",
        "language":"en","path":"docs/quota.md","first":1,"last":1}]});
    let file = ".aethyme/knowledge/selection.json";
    for root in [&fixture.repo, &fixture.worktree] {
        std::fs::write(root.join(file), selection.to_string()).unwrap();
    }
    let args = ["knowledge", "publish", "--allow-write", "--json"];
    let run = |cwd: &Path| -> Value {
        let out = fixture.run(cwd, &args, &GRANT, "");
        serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{out:?}"))
    };
    assert_eq!(run(&fixture.repo)["status"], "denied");
    let preview = run(&fixture.worktree);
    assert_eq!(preview["result"]["preview"], true, "{preview}");
    // The session's scratch directory held the clone and holds nothing now.
    let status = ["broker", "status", "--session", &fixture.session, "--json"];
    let out = fixture.run(&fixture.worktree, &status, &[], "");
    let status: Value = serde_json::from_slice(&out.stdout).unwrap();
    let scratch = status["session"]["scratch_dir"].as_str().unwrap();
    let left = std::fs::read_dir(scratch)
        .unwrap()
        .filter(|entry| {
            let name = entry.as_ref().unwrap().file_name();
            name.to_string_lossy().starts_with("knowledge-publish")
        })
        .count();
    assert_eq!(left, 0);
}

#[test]
fn write_operations_explain_themselves_without_any_switch() {
    let dir = tempfile::tempdir().unwrap();
    for operation in ["enroll", "curate", "mint-id", "publish", "coverage"] {
        let out = Command::new(env!("CARGO_BIN_EXE_aethyme"))
            .current_dir(dir.path())
            .env_remove("AETHYME_KNOWLEDGE_K6")
            .env_remove("AETHYME_KNOWLEDGE_K2")
            .args(["knowledge", operation, "--help"])
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{operation}: {text}");
        let usage = format!("Usage: aethyme knowledge {operation}");
        assert!(text.starts_with(&usage), "{operation}: {text}");
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
