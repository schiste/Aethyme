#![cfg(unix)]
//! A failed gate with automatic knowledge on and off: the verdict, its output
//! and the exit code are the same, and with the setting off nothing is kept.
use crate::knowledge_delivery_fixture::{Fixture, HEADER, STARTER, git};
use serde_json::{Value, json};
use std::process::Output;

/// Submit a change to a governed file, as the conversation that started.
fn submit(f: &Fixture, json: bool) -> (Output, String) {
    let mut args = vec!["broker", "submit", "--session", &f.session];
    if json {
        args.push("--json");
    }
    let output = f.run(
        &f.worktree,
        &args,
        &[("CLAUDE_CODE_SESSION_ID", STARTER)],
        "",
    );
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    (output, stderr)
}

fn change(f: &Fixture) {
    std::fs::write(f.worktree.join("src/mirror/quota.rs"), "// changed\n").unwrap();
    git(&f.worktree, &["commit", "-qam", "change"]);
}

#[test]
fn a_refusal_keeps_its_verdict_and_adds_what_governs_it_once() {
    let f = Fixture::new(true);
    change(&f);
    let (output, stderr) = submit(&f, false);
    assert_eq!(output.status.code(), Some(4), "{stderr}");
    let verdict = stderr.find("gates failed on the merged tree").unwrap();
    let context = stderr.find(HEADER).unwrap();
    assert!(verdict < context, "{stderr}");
    // The failed gate's record. The changed path's was shown at the start.
    assert!(stderr.contains("Path leases"), "{stderr}");
    assert!(!stderr.contains("Mirror quota"), "{stderr}");
    assert!(!stderr.contains("Reading room"), "{stderr}");
    assert!(
        stderr.trim_end().ends_with("The refusal above stands."),
        "{stderr}"
    );
    let (output, stderr) = submit(&f, true);
    assert_eq!(output.status.code(), Some(4), "{stderr}");
    assert!(!stderr.contains(HEADER), "{stderr}");
    let outcome: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(outcome["entry"]["status"], "rejected");
}

#[test]
fn with_the_setting_off_nothing_is_said_or_kept() {
    let f = Fixture::new(false);
    let state = f.repo.join(".git/aethyme/knowledge");
    assert!(f.started["knowledge_context"].is_null());
    change(&f);
    let (output, stderr) = submit(&f, false);
    assert_eq!(output.status.code(), Some(4), "{stderr}");
    assert!(!stderr.contains("Repository knowledge"), "{stderr}");
    let lease = f.worktree.join("src/lease.rs");
    for name in ["SessionStart", "UserPromptSubmit", "PreToolUse"] {
        let event = json!({"session_id":"conversation-two","prompt":"mirror quota",
            "tool_name":"Edit","tool_input":{"file_path":lease}});
        let out = f.hook(&f.worktree, name, &event);
        assert!(!out.contains("Repository knowledge"), "{name}: {out}");
    }
    assert!(!state.exists());
    // Turned off after use: the next governed edit forgets what was shown.
    let f = Fixture::new(true);
    let state = f.repo.join(".git/aethyme/knowledge");
    assert!(state.is_dir());
    let off = "[knowledge]\nenabled = false\n";
    std::fs::write(f.repo.join(".aethyme/config.toml"), off).unwrap();
    let event = json!({"session_id":"conversation-two","tool_name":"Edit",
        "tool_input":{"file_path":f.worktree.join("src/lease.rs")}});
    let out = f.hook(&f.worktree, "PreToolUse", &event);
    assert!(!out.contains("Repository knowledge"), "{out}");
    assert!(!state.exists());
}
