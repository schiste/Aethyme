#![cfg(unix)]
//! What an event reads, from the spans of its own metric row, and what
//! happens to a verdict when the delivery rules cannot be read.
use crate::knowledge_delivery_fixture::{Fixture, HEADER};
use serde_json::{Value, json};

/// The metric row of one event from the session's worktree, as text.
fn row(f: &Fixture, name: &str, event: &Value) -> String {
    let worktree = f.worktree.to_str().unwrap();
    let output = f.run(
        &f.worktree,
        &["hook", name, "--repo", worktree],
        &[("AETHYME_MEASURE_OUTPUT", "1")],
        &event.to_string(),
    );
    assert!(output.status.success(), "{output:?}");
    let log = f.repo.join(".aethyme/logs/command-metrics.jsonl");
    let rows = std::fs::read_to_string(log).unwrap();
    let last = rows.lines().last().unwrap();
    assert!(last.contains(&format!("hook.{name}")), "{last}");
    last.to_owned()
}

#[test]
fn only_an_edit_of_a_governed_path_opens_the_catalogue() {
    let f = Fixture::new(true);
    let call = |tool: &str, path: &str| {
        let event = json!({"session_id":"conversation-two","tool_name":tool,
            "tool_input":{"file_path":f.worktree.join(path)}});
        row(&f, "PreToolUse", &event)
    };
    let read = call("Read", "src/lease.rs");
    assert!(!read.contains("knowledge_"), "{read}");
    let ungoverned = call("Edit", "src/other.rs");
    let counter = "knowledge_touch_ungoverned";
    assert!(ungoverned.contains(counter), "{ungoverned}");
    for absent in [
        "knowledge_catalogue",
        "knowledge_switch",
        "knowledge_paths_rebuilt",
    ] {
        assert!(!ungoverned.contains(absent), "{ungoverned}");
    }
    let governed = call("Edit", "src/lease.rs");
    assert!(governed.contains("knowledge_touch_delivered"), "{governed}");
    assert!(governed.contains("knowledge_catalogue"), "{governed}");
    for private in ["src/lease.rs", "conversation-two", "Path leases"] {
        assert!(!governed.contains(private), "{governed}");
    }
    // A prompt of an agent holding records loads the catalogue once and
    // reads the session's branch without a Git child. The first prompt also
    // builds the session view, which asks Git itself; the next one does not.
    let held = json!({"session_id":"conversation-two","prompt":"mirror quota"});
    row(&f, "UserPromptSubmit", &held);
    let held: Value = serde_json::from_str(&row(&f, "UserPromptSubmit", &held)).unwrap();
    assert!(
        held["phase_timings_ms"]["knowledge_branch"].is_number(),
        "{held}"
    );
    // A row leaves out a count of one when the span has a timing, so a load
    // that took a millisecond shows only there.
    let timed = u64::from(held["phase_timings_ms"]["knowledge_snapshot"].is_number());
    let loads = held["phase_counts"]["knowledge_snapshot"].as_u64();
    assert_eq!(loads.unwrap_or(timed), 1, "{held}");
    let children = held["git_child_by_subcommand"].to_string();
    assert!(!children.contains("rev_parse"), "{held}");
    // Nor does a prompt of an agent that was shown nothing.
    let prompt = json!({"session_id":"conversation-three","prompt":"mirror quota"});
    let prompt = row(&f, "UserPromptSubmit", &prompt);
    assert!(!prompt.contains("knowledge_catalogue"), "{prompt}");

    let off = Fixture::new(false);
    let event = json!({"session_id":"conversation-two","prompt":"mirror quota",
        "tool_name":"Edit","tool_input":{"file_path":off.worktree.join("src/lease.rs")}});
    for name in ["UserPromptSubmit", "PreToolUse"] {
        let row = row(&off, name, &event);
        assert!(!row.contains("knowledge_"), "{row}");
    }
}

#[test]
fn unreadable_rules_change_no_verdict_and_give_nothing() {
    let f = Fixture::new(true);
    let run = || {
        let args = [
            "broker",
            "advanced",
            "gates",
            "run",
            "--session",
            &f.session,
        ];
        let output = f.run(&f.worktree, &args, &[("CODEX_THREAD_ID", "codex-one")], "");
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert_eq!(output.status.code(), Some(1), "{stderr}");
        assert!(
            stderr.contains("one or more gates did not pass"),
            "{stderr}"
        );
        stderr
    };
    std::fs::write(f.worktree.join("src/other.rs"), "// changed\n").unwrap();
    let rules = f.worktree.join(".aethyme/knowledge/delivery.json");
    let valid = std::fs::read(&rules).unwrap();
    std::fs::write(&rules, "{").unwrap();
    let refused = run();
    assert!(!refused.contains(HEADER), "{refused}");
    std::fs::write(&rules, valid).unwrap();
    let refused = run();
    assert!(refused.contains("Path leases"), "{refused}");
}

#[test]
fn a_stop_leaves_the_artifact_sweep_to_session_start() {
    let f = Fixture::new(false);
    let stop = row(&f, "Stop", &json!({"session_id":"conversation-one"}));
    assert!(stop.contains("open_contract_backfill"), "{stop}");
    let sweep = ["open_gc_inline_sweep", "open_gc_worker_admission"];
    // Nor does a waited-for hook ask Git which checkout it is in.
    assert!(!stop.contains("rev_parse"), "{stop}");
    let edit = json!({"session_id":"conversation-one","tool_name":"Edit",
        "tool_input":{"file_path":f.worktree.join("src/other.rs")}});
    let edit = row(&f, "PreToolUse", &edit);
    assert!(!edit.contains("rev_parse"), "{edit}");
    for span in sweep {
        assert!(!stop.contains(span), "{stop}");
    }
    let start = row(
        &f,
        "SessionStart",
        &json!({"session_id":"conversation-one"}),
    );
    for span in sweep {
        assert!(start.contains(span), "{start}");
    }
}
