#![cfg(unix)]
//! Automatic knowledge end to end with the repository setting and no
//! knowledge variables: session start, first touch and withdrawal.
use crate::knowledge_delivery_fixture::{Fixture, HEADER, STARTER};
use serde_json::{Value, json};
use std::path::Path;

/// An edit as Claude Code reports it, from a subagent when `agent` is set.
fn edit(path: &Path, conversation: &str, agent: Option<&str>) -> Value {
    json!({"session_id":conversation,"agent_id":agent,"tool_name":"Edit",
        "tool_input":{"file_path":path}})
}

#[test]
fn a_start_is_told_once_and_a_prompt_brings_nothing() {
    let f = Fixture::new(true);
    let text = f.started["knowledge_context"]["text"].as_str().unwrap();
    assert!(text.starts_with(HEADER), "{text}");
    assert!(text.contains("Mirror quota"), "{text}");
    // The task names the reading room too, but that record is for people.
    assert!(!text.contains("Reading room"), "{text}");
    let grant = [("AETHYME_KNOWLEDGE_K6", "1")];
    let asked = f.run(&f.repo, &["knowledge", "brief", "reading room"], &grant, "");
    let asked = String::from_utf8(asked.stdout).unwrap();
    assert!(asked.contains("Reading room"), "{asked}");

    let start = |cwd: &Path, conversation: &str, source: &str| {
        let event = json!({"session_id":conversation,"source":source});
        let out = f.hook(cwd, "SessionStart", &event);
        assert!(!out.contains("Reading room"), "{out}");
        out.matches(HEADER).count()
    };
    // Whoever read the command's output is not told again by the hook.
    assert_eq!(start(&f.worktree, STARTER, "startup"), 0);
    assert_eq!(start(&f.worktree, "conversation-two", "startup"), 1);
    assert_eq!(start(&f.worktree, "conversation-two", "resume"), 0);
    assert_eq!(start(&f.worktree, "conversation-two", "compact"), 1);
    // The main checkout names no session, but the agent holds one.
    assert_eq!(start(&f.repo, STARTER, "compact"), 1);
    let prompt = json!({"session_id":"conversation-three",
        "prompt":"how does the mirror quota refuse uploads"});
    let out = f.hook(&f.worktree, "UserPromptSubmit", &prompt);
    assert!(!out.contains("Repository knowledge"), "{out}");
}

#[test]
fn a_governed_path_is_told_once_per_agent_from_any_directory() {
    let f = Fixture::new(true);
    let touch = |event: &Value| f.hook(&f.repo, "PreToolUse", event);
    let lease = f.worktree.join("src/lease.rs");
    let first = touch(&edit(&lease, STARTER, None));
    assert_eq!(first.matches(HEADER).count(), 1, "{first}");
    assert!(first.contains("Path leases"), "{first}");
    assert!(!touch(&edit(&lease, STARTER, None)).contains(HEADER));
    // Shown at the start already.
    let quota = f.worktree.join("src/mirror/quota.rs");
    assert!(!touch(&edit(&quota, STARTER, None)).contains(HEADER));
    // A subagent has its own context.
    for path in [&lease, &quota] {
        let sub = touch(&edit(path, STARTER, Some("sub")));
        assert_eq!(sub.matches(HEADER).count(), 1, "{sub}");
        let again = touch(&edit(path, STARTER, Some("sub")));
        assert!(!again.contains(HEADER), "{again}");
    }
    for path in ["src/other.rs", "src/room.rs", "src/new/file.rs"] {
        let out = touch(&edit(&f.worktree.join(path), "conversation-two", None));
        assert!(!out.contains("Repository knowledge"), "{path}: {out}");
    }
    // The same file outside the session's worktree belongs to no session.
    let main = touch(&edit(
        &f.repo.join("src/lease.rs"),
        "conversation-two",
        None,
    ));
    assert!(!main.contains("Repository knowledge"), "{main}");
    let patch = json!({"session_id":"codex-one","cwd":f.worktree,"tool_name":"apply_patch",
        "tool_input":{"command":"*** Begin Patch\n*** Update File: src/lease.rs\n*** End Patch"}});
    assert_eq!(touch(&patch).matches(HEADER).count(), 1);

    let claim = |path: &str| {
        let args = ["broker", "advanced", "leases", "claim", path, "--session"];
        let args = [&args[..], &[f.session.as_str(), "--json"]].concat();
        let output = f.run(&f.worktree, &args, &[("CODEX_THREAD_ID", "codex-two")], "");
        assert!(output.status.success(), "{output:?}");
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        reply["knowledge_context"]["text"].to_string()
    };
    assert_eq!(claim("src/other.rs"), "null");
    assert!(claim("src/lease.rs").contains("Path leases"));
    assert_eq!(claim("src/lease.rs"), "null");
}

#[test]
fn a_prompt_withdraws_what_changed_once() {
    let f = Fixture::new(true);
    let lease = f.worktree.join("src/lease.rs");
    let first = f.hook(&f.worktree, "PreToolUse", &edit(&lease, STARTER, None));
    assert!(first.contains("Path leases"), "{first}");
    std::fs::write(f.worktree.join("docs/leases.md"), "Rewritten.\n").unwrap();
    let prompt = |conversation: &str| {
        let event = json!({"session_id":conversation,"prompt":"continue"});
        f.hook(&f.worktree, "UserPromptSubmit", &event)
    };
    let told = prompt(STARTER);
    assert!(told.contains("no longer as shown"), "{told}");
    assert!(!told.contains(HEADER), "{told}");
    assert!(!prompt(STARTER).contains("no longer as shown"));
    // Another agent was never shown it.
    assert!(!prompt("conversation-two").contains("no longer as shown"));
}
