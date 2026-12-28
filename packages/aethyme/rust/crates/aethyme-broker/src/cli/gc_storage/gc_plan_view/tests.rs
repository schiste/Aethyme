//! The exact text `gc plan` prints.
//!
//! `out!` writes to the process's stdout, which the test harness does not
//! capture, so each case renders in a child of this test binary and the parent
//! compares what the child wrote between two markers.

use super::*;
use serde_json::{Value, json};

const CASE: &str = "AETHYME_TEST_GC_PLAN_VIEW_CASE";

#[test]
fn render_in_a_child_process() {
    let Ok(case) = std::env::var(CASE) else {
        return;
    };
    let case: Value = serde_json::from_str(&case).unwrap();
    let plan: crate::GcPlan = serde_json::from_value(case["plan"].clone()).unwrap();
    out!("@@begin");
    render_gc_plan(
        &plan,
        case["detail"].as_bool().unwrap(),
        case["full_scan"].as_bool().unwrap(),
    );
    out!("@@end");
}

fn printed(plan: &Value, detail: bool, full_scan: bool) -> String {
    let (_, module) = module_path!().split_once("::").unwrap();
    let case = json!({"plan": plan, "detail": detail, "full_scan": full_scan});
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .arg(format!("{module}::render_in_a_child_process"))
        .args(["--exact", "--nocapture", "--test-threads=1"])
        .env(CASE, case.to_string())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let (_, rest) = stdout.split_once("@@begin\n").unwrap();
    let (printed, _) = rest.split_once("@@end\n").unwrap();
    printed.to_string()
}

fn lines(expected: &[&str]) -> String {
    expected.iter().map(|line| format!("{line}\n")).collect()
}

/// A plan with nothing in it, with `overrides` replacing its members.
fn plan(overrides: Value) -> Value {
    let mut plan = json!({
        "schema_version": 4,
        "digest": "d1",
        "evaluated_at": 864_000_000,
        "policy": serde_json::to_value(crate::RetentionPolicy::default()).unwrap(),
        "rows": [], "files": [], "worktrees": [], "artifacts": [], "orphans": [],
        "blockers": [],
        "estimated_reclaimable_bytes": 0,
        "estimated_retained_bytes": 0,
        "estimated_blocked_bytes": 0,
    });
    for (key, value) in overrides.as_object().unwrap() {
        plan[key] = value.clone();
    }
    plan
}

const EMPTY_TOTALS: &str = "0 rows, 0 files, 0 represented worktrees, 0 build caches, 0 gate cache entries, 0 orphaned roots, 0 B reclaimable";
const NO_BUILD_OUTPUT: &str =
    "  build output reclaimable: 0 B (finished sessions' build caches and gate cache entries)";
const NOTHING_RETAINED: &str = "  retained: 0 B; blocked by policy or provenance: 0 B";
const WITHIN: &str = "  within budget: candidates ordered oldest first";

#[test]
fn an_empty_plan_says_whether_it_can_be_applied() {
    let header = format!("GC plan d1: {EMPTY_TOTALS}");
    assert_eq!(
        printed(&plan(json!({})), false, false),
        lines(&[
            &header,
            NO_BUILD_OUTPUT,
            NOTHING_RETAINED,
            WITHIN,
            "  apply: nothing eligible",
        ]),
    );
    let incomplete = format!("GC plan incomplete; no apply digest: {EMPTY_TOTALS}");
    assert_eq!(
        printed(&plan(json!({"digest": ""})), false, false),
        lines(&[
            &incomplete,
            NO_BUILD_OUTPUT,
            NOTHING_RETAINED,
            WITHIN,
            "  apply: unavailable until the plan is complete",
        ]),
    );
}

fn row(id: i64) -> Value {
    json!({"kind": "gate_result", "id": id, "recorded_at": 100 + id, "estimated_bytes": 10})
}

fn every_candidate() -> Value {
    json!({
        "rows": [row(1), row(2), row(3), row(4), row(5), row(6)],
        "files": [
            {"path": "a.log", "action": "delete", "before_sha256": "aa", "after_sha256": null,
             "bytes_before": 9, "bytes_after": 0, "source_row_ids": []},
            {"path": "m.jsonl", "action": "rewrite", "before_sha256": "bb", "after_sha256": "cc",
             "bytes_before": 30, "bytes_after": 12, "source_row_ids": [1]},
        ],
        "worktrees": [
            {"session_id": 2, "worktree_path": "/w/2", "worktree_present": true,
             "branch_ref": "refs/heads/a", "branch_tip": "abc", "estimated_bytes": 2048,
             "closed_at": 1},
            {"session_id": 3, "worktree_path": "/w/3", "worktree_present": false,
             "branch_ref": "refs/heads/b", "branch_tip": null, "estimated_bytes": 1,
             "closed_at": 1},
        ],
        "artifacts": [
            {"session_id": 4, "worktree_path": "/w/4", "relative_dir": "target",
             "estimated_bytes": 1_048_576, "idle_days": 9},
        ],
        "declined_artifacts": [
            {"session_id": 5, "worktree_path": "/w/5", "relative_dir": "blob",
             "estimated_bytes": 1536, "reason": "unknown ignored directory"},
        ],
        "estimated_declined_artifact_bytes": 1536,
        "orphans": [
            {"repository_key": "k", "worktree_root": "/o/root", "repository_root": "/o/repo",
             "estimated_bytes": 5, "reason": "owner gone"},
        ],
        "recovery_archives": [
            {"path": "/arch/1", "session_id": 6, "head": "h", "created_at_ms": 259_200_000,
             "landed": true, "estimated_bytes": 1024, "reason": "landed"},
        ],
        "recovery_archive_inventory": {
            "root": "/arch", "count": 2, "estimated_bytes": 2048,
            "oldest_created_at_ms": 86_400_000, "unowned": ["/arch/x: no manifest"],
        },
        "checkpoint_pin_releases": [
            {"session_id": 7, "queue_entry_id": 8, "recorded_at": 1, "estimated_bytes": 0,
             "reason": "closed"},
        ],
        "publication_exposure_expiries": [
            {"exposure_id": 9, "queue_entry_id": 10, "created_at": 1, "age_days": 31,
             "reason": "past policy age"},
        ],
        "blockers": [
            {"kind": "session_open", "id": 11, "reason": "still open"},
            {"kind": "unmeasured", "id": null, "reason": "not sized"},
        ],
        "blocker_summary": [
            {"kind": "session_open", "count": 2, "retained_bytes": 1024, "oldest_id": 7,
             "oldest_age_days": 40, "age_policy_days": 30, "age_exceeded": true},
            {"kind": "young", "count": 1, "retained_bytes": 0, "oldest_age_days": 3},
            {"kind": "path", "count": 1, "retained_bytes": 0, "oldest_id": 5,
             "age_policy_days": 30},
        ],
        "worktree_blocker_summary": [
            {"kind": "dirty", "count": 1, "retained_bytes": 2048},
            {"kind": "unproven", "count": 2, "retained_bytes": 1},
        ],
    })
}

const CANDIDATE_LINES: [&str; 11] = [
    "  file: Delete a.log (9 -> 0 bytes; before aa)",
    "  file: Rewrite m.jsonl (30 -> 12 bytes; before bb)",
    "  worktree: session 2 /w/2 (2048 bytes)",
    "    ref: refs/heads/a at abc",
    "  worktree: session 3 /w/3 (1 bytes)",
    "    ref: refs/heads/b at missing",
    "  build cache: session 4 /w/4/target (1.0 MiB, idle 9 days)",
    "  ignored but unclassified: session 5 /w/5/blob (1.5 KiB) — unknown ignored directory",
    "  orphaned root: /o/root (5 B) — owner gone",
    "    owning repository: /o/repo (missing)",
    "  recovery archive: /arch/1 (session 6, 7 days old, 1.0 KiB) — landed",
];

const AFTER_CANDIDATE_LINES: [&str; 13] = [
    "  recovery archives: 2 in /arch (2.0 KiB), 1 proposed, oldest 9 days",
    "    kept, not the broker's to remove: /arch/x: no manifest",
    "  checkpoint pin: session 7 queue 8 (closed; releasing broker metadata does not remove committed work)",
    "  publication expiry: exposure 9 queue 10 (31 days old; past policy age)",
    "  protections by kind:",
    "    session_open: 2 blockers, 1.0 KiB retained, oldest 40d, oldest member 7, policy 30d, age exceeded",
    "    young: 1 blocker, 0 B retained, oldest 3d",
    "    path: 1 blocker, 0 B retained",
    "  blocked retained bytes by kind:",
    "    dirty: 1 blocker, 2.0 KiB retained",
    "    unproven: 2 blockers, 1 B retained",
    "  protected: session_open 11 — still open",
    "  protected: unmeasured — not sized",
];

#[test]
fn every_candidate_list_prints_its_rows_and_caps_without_detail() {
    let plan = plan(every_candidate());
    let header = "GC plan d1: 6 rows, 2 files, 2 represented worktrees, 1 build caches, 0 gate cache entries, 1 orphaned roots, 0 B reclaimable";
    let ignored =
        "  ignored but unclassified: 1 directory, 1.5 KiB; reported only, not reclaimable";
    for (detail, shown) in [(false, 5), (true, 6)] {
        let mut expected = lines(&[header, NO_BUILD_OUTPUT, ignored, NOTHING_RETAINED, WITHIN]);
        for id in 1..=shown {
            expected += &format!("  row: GateResult {id} at {} (10 bytes)\n", 100 + id);
        }
        if !detail {
            expected += "    ... and 1 more; rerun with --detail to list them\n";
        }
        expected += &lines(&CANDIDATE_LINES);
        expected += &lines(&AFTER_CANDIDATE_LINES);
        expected += "  apply: aethyme broker gc apply --confirm d1\n";
        assert_eq!(printed(&plan, detail, false), expected, "detail {detail}");
    }
}

#[test]
fn any_one_candidate_list_alone_makes_the_plan_applicable() {
    let all = every_candidate();
    let gate = json!({"entry": "e", "cache_key": "k", "path": "/g/e", "estimated_bytes": 1,
        "last_used_at_ms": 1, "age_days": 1, "reason": "r"});
    let environment = json!({"path": "/env/e", "component": "c", "digest": "0123",
        "estimated_bytes": 1, "reason": "r"});
    for (key, value) in [
        ("rows", all["rows"].clone()),
        ("files", all["files"].clone()),
        ("worktrees", all["worktrees"].clone()),
        ("artifacts", all["artifacts"].clone()),
        ("orphans", all["orphans"].clone()),
        ("gate_caches", json!([gate])),
        ("environment_caches", json!([environment])),
        (
            "checkpoint_pin_releases",
            all["checkpoint_pin_releases"].clone(),
        ),
        (
            "publication_exposure_expiries",
            all["publication_exposure_expiries"].clone(),
        ),
        ("recovery_archives", all["recovery_archives"].clone()),
    ] {
        let mut overrides = json!({});
        overrides[key] = value;
        let text = printed(&plan(overrides), false, false);
        assert!(
            text.ends_with("\n  apply: aethyme broker gc apply --confirm d1\n"),
            "{key}: {text}"
        );
    }
}

#[test]
fn the_apply_command_repeats_the_flags_the_plan_was_made_with() {
    let overrides = json!({
        "rows": [row(1)],
        "blockers": [{"kind": "orphans_excluded", "id": null, "reason": "excluded"}],
        "gate_cache": {"root": "/g", "repository_key": "k", "budget_bytes": 0,
            "total_bytes": 0, "reclaimable_bytes": 0, "held_bytes": 0,
            "include_active": true, "entries": []},
    });
    let text = printed(&plan(overrides), false, true);
    assert!(
        text.ends_with(
            "\n  apply: aethyme broker gc apply --confirm d1 --include-active-gate-cache --full-scan --exclude-orphans\n"
        ),
        "{text}"
    );
}

fn gate_entry(entry: &str, disposition: &str, bytes: Value, age: Value) -> Value {
    let mut value = json!({"entry": entry, "cache_key": "k", "path": "/g/x",
        "disposition": disposition, "reason": "why"});
    if !bytes.is_null() {
        value["estimated_bytes"] = bytes;
    }
    if !age.is_null() {
        value["age_days"] = age;
    }
    value
}

fn gate_cache(include_active: bool, active_bytes: u64, holders: Value, entries: Value) -> Value {
    json!({"gate_cache": {"root": "/g", "repository_key": "k", "budget_bytes": 2048,
        "total_bytes": 4096, "reclaimable_bytes": 1024, "held_bytes": 512,
        "active_bytes": active_bytes, "include_active": include_active,
        "holders": holders, "entries": entries}})
}

/// The lines between the build-output line and the retained line.
fn section(overrides: Value, detail: bool) -> Vec<String> {
    let text = printed(&plan(overrides), detail, false);
    let all: Vec<&str> = text.lines().collect();
    let end = all
        .iter()
        .position(|line| *line == NOTHING_RETAINED)
        .unwrap();
    all[2..end].iter().map(|line| line.to_string()).collect()
}

#[test]
fn the_gate_cache_section_names_every_disposition() {
    let entries = json!([
        gate_entry("a", "reclaimable", json!(1024), json!(3)),
        gate_entry("b", "held", Value::Null, Value::Null),
        gate_entry("c", "active", json!(1), json!(0)),
        gate_entry("d", "within_budget", json!(1), json!(1)),
        gate_entry("e", "unmeasured", json!(1), json!(1)),
        gate_entry("f", "held", json!(1), json!(1)),
    ]);
    let holders = json!(["pid 1", "gate lock"]);
    let summary = "  gate cache: 4.0 KiB in 6 entries at /g; 100 B kept (active), 512 B held by running gates, 1.0 KiB reclaimable; budget for older entries 2.0 KiB";
    assert_eq!(
        section(gate_cache(false, 100, holders, entries), false),
        [
            summary,
            "    the active cache is kept because the next gate reuses it; `gc plan --include-active-gate-cache` proposes it too (the next gate will rebuild from scratch)",
            "    held: pid 1",
            "    held: gate lock",
            "    reclaimable a (1.0 KiB, used 3d ago) — why",
            "    held b (unknown bytes, last use unknown) — why",
            "    kept (active) c (1 B, used 0d ago) — why",
            "    kept d (1 B, used 1d ago) — why",
            "    unmeasured e (1 B, used 1d ago) — why",
            "    ... and 1 more; rerun with --detail to list them",
        ],
    );
    let one = json!([gate_entry("a", "active", json!(1), json!(1))]);
    let single = "  gate cache: 4.0 KiB in 1 entry at /g; 0 B kept (active), 512 B held by running gates, 1.0 KiB reclaimable; budget for older entries 2.0 KiB";
    assert_eq!(
        section(gate_cache(false, 0, json!([]), one), false),
        [single, "    kept (active) a (1 B, used 1d ago) — why"],
    );
    let included = "  gate cache: 4.0 KiB in 0 entries at /g; 100 B kept (active), 512 B held by running gates, 1.0 KiB reclaimable; budget for older entries 2.0 KiB";
    assert_eq!(
        section(gate_cache(true, 100, json!([]), json!([])), false),
        [
            included,
            "    --include-active-gate-cache: the most recently used cache of each kind is proposed; the next gate will rebuild from scratch",
        ],
    );
}

fn environment(complete: bool, entries: Value) -> Value {
    json!({"root": "/env", "complete": complete, "budget_bytes": 4096,
        "host_total_bytes": 3072, "build_entries": entries, "build_bytes": 2048,
        "in_use_entries": 1, "in_use_bytes": 1024, "reclaimable_bytes": 512,
        "template_entries": entries})
}

#[test]
fn the_environment_cache_section_reports_totals_only_when_it_has_them() {
    assert_eq!(
        section(
            json!({"environment_cache": environment(true, json!(1))}),
            false
        ),
        [
            "  environment cache: 2.0 KiB in 1 build at /env; 1.0 KiB in use, 512 B reclaimable; 1 template; budget 4.0 KiB for the whole cache (3.0 KiB used)"
        ],
    );
    assert_eq!(
        section(
            json!({"environment_cache": environment(true, json!(2))}),
            false
        ),
        [
            "  environment cache: 2.0 KiB in 2 builds at /env; 1.0 KiB in use, 512 B reclaimable; 2 templates; budget 4.0 KiB for the whole cache (3.0 KiB used)"
        ],
    );
    assert_eq!(
        section(
            json!({"environment_cache": environment(true, Value::Null)}),
            false
        ),
        ["  environment cache: inventory status is invalid at /env"],
    );
    let mut refused = environment(false, json!(1));
    refused["refusal_code"] = json!("busy");
    refused["refused"] = json!("live use unknown");
    let candidate = json!({"path": "/env/e", "component": "node", "digest": "0123",
        "estimated_bytes": 1024, "reason": "least recently used"});
    assert_eq!(
        section(
            json!({"environment_cache": refused, "environment_caches": [candidate]}),
            false
        ),
        [
            "  environment cache: incomplete inventory at /env; totals withheld (budget 4.0 KiB)",
            "    inventory refusal (busy)",
            "    nothing proposed: live use unknown",
            "    reclaimable node/0123 (1.0 KiB) — least recently used",
        ],
    );
}

#[test]
fn deferred_checks_say_what_to_do_next() {
    let narrow = "  next: use `aethyme broker gc reclaim plan --session <id>` for one session's build caches or repeat with `aethyme broker gc plan --full-scan` for an exhaustive inventory";
    let archives =
        "  recovery archives: nonempty archive inventory is verified only by --full-scan";
    let resolve = "  next: resolve the deferred checks and review a new plan";
    let warning = json!([{"field": "policy.x", "message": "unknown key"}]);
    let header = format!("GC plan d1: {EMPTY_TOTALS}");
    let warned = "  retention warning: policy.x: unknown key";
    let unavailable = "  apply: unavailable until the plan is complete";
    for (checks, full_scan, listed, after) in [
        (
            json!(["recovery_archives", "sizes"]),
            false,
            "  deferred checks: recovery_archives, sizes",
            vec![archives, narrow],
        ),
        (
            json!(["sizes"]),
            false,
            "  deferred checks: sizes",
            vec![narrow],
        ),
        (
            json!(["recovery_archives"]),
            true,
            "  deferred checks: recovery_archives",
            vec![resolve],
        ),
    ] {
        let overrides = json!({"retention_config_warnings": warning, "deferred_checks": checks});
        let mut expected = vec![header.as_str(), NO_BUILD_OUTPUT, warned, listed];
        expected.extend(after);
        expected.extend([NOTHING_RETAINED, WITHIN, unavailable]);
        assert_eq!(
            printed(&plan(overrides), false, full_scan),
            lines(&expected),
            "{checks} {full_scan}"
        );
    }
}

/// Everything after the retained line, without the apply line.
fn verdict_section(overrides: Value) -> Vec<String> {
    let text = printed(&plan(overrides), false, false);
    let all: Vec<&str> = text.lines().collect();
    let start = all
        .iter()
        .position(|line| line.starts_with("  retained: "))
        .unwrap();
    all[start + 1..all.len() - 1]
        .iter()
        .map(|line| line.to_string())
        .collect()
}

#[test]
fn the_budget_line_follows_the_verdict_and_order() {
    for (verdict, clears, expected) in [
        (
            "over",
            true,
            "  over budget by 1.0 KiB: candidates ordered largest first; applying this plan clears the budget",
        ),
        (
            "over",
            false,
            "  over budget by 1.0 KiB: candidates ordered largest first; applying all of this plan still leaves retention over budget",
        ),
        (
            "within",
            true,
            "  within budget: candidates ordered largest first",
        ),
        (
            "unknown",
            true,
            "  budget undecided, retained total is a floor: candidates ordered largest first",
        ),
        (
            "unset",
            true,
            "  no retained bytes budget configured: candidates ordered largest first",
        ),
    ] {
        let overrides = json!({"budget_verdict": verdict, "reclaim_order": "largest_first",
            "retained_bytes_deficit": 1024, "clears_retained_bytes_budget": clears});
        assert_eq!(verdict_section(overrides), [expected], "{verdict} {clears}");
    }
}

#[test]
fn unmeasured_and_unclaimed_directories_are_reported_apart() {
    for (count, expected) in [
        (
            1,
            "  size measurement: 1 retained directory has never been sized, so byte totals are a floor",
        ),
        (
            2,
            "  size measurement: 2 retained directories have never been sized, so byte totals are a floor",
        ),
    ] {
        assert_eq!(
            verdict_section(json!({"unmeasured_directory_count": count})),
            [WITHIN, expected],
        );
    }
    let sweep = |unclaimed: u64, directories: u64, roots: u64, sized: bool, entries: Value| {
        json!({"reconciliation": {"schema_version": 1, "scanned_root_count": roots,
            "directory_count": directories, "claimed_count": 0, "unclaimed_count": unclaimed,
            "unclaimed_bytes": 2048, "sized": sized, "unclaimed": entries}})
    };
    let entries = json!([
        {"path": "/w/a", "kind": "git_checkout", "estimated_bytes": 1024},
        {"path": "/w/b", "kind": "directory"},
    ]);
    assert_eq!(
        verdict_section(sweep(2, 3, 2, true, entries.clone())),
        [
            WITHIN,
            "  unclaimed by any session (2 of 3 directories under 2 broker worktree roots, 2.0 KiB): reported only, `gc apply` does not remove these",
            "  unclaimed: /w/a (git_checkout, 1.0 KiB)",
            "  unclaimed: /w/b (directory)",
        ],
    );
    assert_eq!(
        verdict_section(sweep(1, 1, 1, false, json!([]))),
        [
            WITHIN,
            "  unclaimed by any session (1 of 1 directory under 1 broker worktree root, unsized): reported only, `gc apply` does not remove these",
        ],
    );
    assert_eq!(verdict_section(sweep(0, 3, 1, true, entries)), [WITHIN]);
}

#[test]
fn an_inventory_without_an_oldest_archive_omits_its_age() {
    let inventory = json!({"recovery_archive_inventory":
        {"root": "/arch", "count": 0, "estimated_bytes": 0}});
    assert_eq!(
        verdict_section(inventory),
        [WITHIN, "  recovery archives: 0 in /arch (0 B), 0 proposed"],
    );
}
