//! What `broker advanced resources` prints and refuses, action by action.

use std::path::{Path, PathBuf};
use std::process::Output;

use aethyme_broker::{
    HostResourceCoordinator, HostResourceKind, HostResourceRequest, HostResourceRequirement,
};
use serde_json::{Value, json};

mod common;

const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");
const DEAD_PID: u32 = i32::MAX as u32 - 1;

struct Host {
    temp: tempfile::TempDir,
}

impl Host {
    fn new() -> Self {
        Self {
            temp: tempfile::tempdir().unwrap(),
        }
    }

    fn state(&self) -> PathBuf {
        self.temp.path().join("state")
    }

    fn coordinator(&self) -> HostResourceCoordinator {
        HostResourceCoordinator::open(&self.state().join("host-resources.db")).unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut full = vec!["advanced", "resources"];
        full.extend_from_slice(args);
        common::broker_cli(CLI, &full)
            .current_dir(self.temp.path())
            .env("AETHYME_HOST_STATE_DIR", self.state())
            .output()
            .unwrap()
    }

    /// `resources reap` is spelled `gc reap`.
    fn reap(&self, args: &[&str]) -> Output {
        let mut full = vec!["gc", "reap"];
        full.extend_from_slice(args);
        common::broker_cli(CLI, &full)
            .current_dir(self.temp.path())
            .env("AETHYME_HOST_STATE_DIR", self.state())
            .output()
            .unwrap()
    }

    fn request_file(&self, request: &HostResourceRequest) -> String {
        let path = self
            .temp
            .path()
            .join(format!("{}.json", request.request_id));
        std::fs::write(&path, serde_json::to_vec(request).unwrap()).unwrap();
        path.to_str().unwrap().to_string()
    }

    fn leases(&self) -> Vec<Value> {
        serde_json::from_str(&succeeded(self.run(&["list", "--all", "--json"]))).unwrap()
    }

    fn lease(&self, lease_id: &str) -> Value {
        self.leases()
            .into_iter()
            .find(|lease| lease["lease_id"] == lease_id)
            .unwrap()
    }
}

fn request(
    id: &str,
    holder_pid: Option<u32>,
    resources: Vec<HostResourceRequirement>,
) -> HostResourceRequest {
    HostResourceRequest {
        schema_version: 1,
        request_id: id.into(),
        repository: "owner/repo".into(),
        worktree_fingerprint: id.into(),
        run_id: format!("run-{id}"),
        ttl_seconds: 600,
        holder_pid,
        resources,
    }
}

fn database(name: &str) -> HostResourceRequirement {
    HostResourceRequirement {
        key: "database".into(),
        resource: HostResourceKind::ExclusiveKey { name: name.into() },
    }
}

fn workers(units: u32) -> HostResourceRequirement {
    HostResourceRequirement {
        key: "workers".into(),
        resource: HostResourceKind::Capacity {
            pool: "tests".into(),
            units,
            limit: 4,
            pressure: None,
        },
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

fn succeeded(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}{}",
        stdout(&output),
        stderr(&output)
    );
    stdout(&output)
}

fn value(output: Output) -> Value {
    serde_json::from_str(&succeeded(output)).unwrap()
}

fn refused(output: Output, message: &str) {
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(stdout(&output), "");
    assert!(
        stderr(&output).ends_with(&format!("Error: {message}\n")),
        "expected {message:?}, got {:?}",
        stderr(&output)
    );
}

fn text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_string)
}

fn rendered(lease: &Value) -> String {
    let mut lines = format!(
        "{} generation {} — {} until {}\n",
        text(&lease["lease_id"]),
        lease["generation"],
        text(&lease["state"]),
        lease["expires_at"],
    );
    for allocation in lease["allocations"].as_array().unwrap() {
        lines.push_str(&format!(
            "  {:<20} {:<14} {}\n",
            text(&allocation["key"]),
            text(&allocation["kind"]),
            text(&allocation["value"]),
        ));
    }
    lines
}

const RECONCILE_USAGE: &str =
    "usage: aethyme broker advanced resources reconcile <lease-id> --confirm <generation> [--json]";

#[test]
fn missing_or_conflicting_arguments_are_refused_in_order() {
    let host = Host::new();
    let cases: &[(&[&str], &str)] = &[
        (
            &[],
            "resources requires plan, explain, costs, measure, memory, pressure, acquire, run, artifact-run, renew, release, list, or reconcile",
        ),
        (
            &["pressure", "now", "--apply"],
            "resources pressure takes no positional arguments",
        ),
        (
            &["pressure", "--reclaim-mcp", "--apply"],
            "resources pressure --reclaim-mcp requires --idle-hours <n>",
        ),
        (
            &["pressure", "--apply"],
            "--idle-hours and --apply apply only with --reclaim-mcp",
        ),
        (
            &["pressure", "--idle-hours", "4"],
            "--idle-hours and --apply apply only with --reclaim-mcp",
        ),
        (&["plan"], "resources plan requires <request.json>"),
        (&["explain"], "resources explain requires <request.json>"),
        (&["acquire"], "resources acquire requires <request.json>"),
        (&["renew"], "resources renew requires <grant.json>"),
        (&["release"], "resources release requires <grant.json>"),
        (
            &["run"],
            "resources run requires <request.json> or --units <1-6>",
        ),
        (&["artifact-run"], "resources artifact-run requires <path>"),
        (
            &["run", "absent.json"],
            "resources run requires -- <command> [args...]",
        ),
        (
            &["artifact-run", "one", "two"],
            "resources artifact-run requires -- <command> [args...]",
        ),
        (
            &["artifact-run", "one", "two", "--", "true"],
            "artifact-run requires exactly one repository-relative artifact path",
        ),
        (
            &["artifact-run", "one", "--", "true"],
            "artifact-run requires --session <id>",
        ),
        (&["reconcile"], RECONCILE_USAGE),
        (&["reconcile", "lease"], RECONCILE_USAGE),
        (
            &["reconcile", "lease", "--confirm", "latest"],
            "--confirm must be the full numeric generation; usage: aethyme broker advanced resources reconcile <lease-id> --confirm <generation> [--json]",
        ),
        (
            &["destroy"],
            "unknown resources action \"destroy\"; expected plan, explain, costs, measure, memory, pressure, acquire, run, artifact-run, renew, release, list, reap, or reconcile",
        ),
    ];
    for (args, message) in cases {
        refused(host.run(args), message);
    }
}

#[test]
fn plan_and_explain_report_availability_before_and_after_a_holder() {
    let host = Host::new();
    host.coordinator()
        .acquire(&request("other", None, vec![workers(1)]))
        .unwrap();
    let wanted = request("wanted", None, vec![database("main")]);
    let file = host.request_file(&wanted);

    let plan = value(host.run(&["plan", &file, "--json"]));
    let proposed = &plan["proposed"][0];
    assert_eq!(
        succeeded(host.run(&["plan", &file])),
        format!(
            "Request wanted — available (advisory; acquire is authoritative)\n  proposed {:<20} {:<14} {}\n",
            text(&proposed["key"]),
            text(&proposed["kind"]),
            text(&proposed["value"]),
        )
    );
    let explained = succeeded(host.run(&["explain", &file]));
    assert!(
        explained.starts_with("Request wanted — available\n  waitable: "),
        "{explained}"
    );

    host.coordinator()
        .acquire(&request("holder", None, vec![database("main")]))
        .unwrap();
    let plan = value(host.run(&["plan", &file, "--json"]));
    assert_eq!(plan["available"], false);
    let conflict = &plan["conflicts"][0];
    let blocked = succeeded(host.run(&["plan", &file]));
    assert!(blocked.starts_with("Request wanted — blocked (advisory; acquire is authoritative)\n"));
    assert!(
        blocked.ends_with(&format!(
            "  conflict {:<20} {}\n",
            text(&conflict["resource_key"]),
            text(&conflict["reason"]),
        )),
        "{blocked}"
    );
    let explanation = value(host.run(&["explain", &file, "--json"]));
    assert_eq!(explanation["available"], false);
    assert!(succeeded(host.run(&["explain", &file])).starts_with("Request wanted — blocked\n"));
}

#[test]
fn acquire_renew_and_release_print_the_lease_and_guard_the_grant() {
    let host = Host::new();
    let first = host.request_file(&request("first", None, vec![database("one")]));
    let printed = succeeded(host.run(&["acquire", &first]));
    let lease = host.leases().remove(0);
    let (head, tail) = printed.split_once("Ownership token: ").unwrap();
    assert_eq!(head, rendered(&lease));
    assert!(
        tail.ends_with("\nStore the complete JSON grant privately for renew/release.\n"),
        "{tail}"
    );

    let second = host.request_file(&request("second", None, vec![database("two")]));
    let grant = host.temp.path().join("grant.json");
    let grant = grant.to_str().unwrap();
    let printed = succeeded(host.run(&["acquire", &second, "--grant-out", grant]));
    let saved: Value = serde_json::from_slice(&std::fs::read(grant).unwrap()).unwrap();
    let lease_id = text(&saved["lease"]["lease_id"]);
    assert_eq!(
        printed,
        format!(
            "{}Private grant: {grant}\n",
            rendered(&host.lease(&lease_id))
        )
    );
    refused(
        host.run(&["renew", grant]),
        "resources renew requires --ttl <seconds>",
    );
    refused(
        host.run(&["renew", grant, "--ttl", "-1"]),
        "--ttl must be positive",
    );
    let printed = succeeded(host.run(&["renew", grant, "--ttl", "900"]));
    assert_eq!(printed, rendered(&host.lease(&lease_id)));
    let generation = host.lease(&lease_id)["generation"].clone();
    refused(
        host.run(&["release", &lease_id]),
        &format!(
            "resources release takes the grant JSON written at acquire, not a lease id; {lease_id} is a active lease. The grant carries the ownership token that authorizes release, and a holder that died leaves none to reuse -- reclaim that lease instead: aethyme broker advanced resources reconcile {lease_id} --confirm {generation}"
        ),
    );
    let printed = succeeded(host.run(&["release", grant]));
    assert_eq!(printed, rendered(&host.lease(&lease_id)));
    assert_eq!(host.lease(&lease_id)["state"], "released");

    let third = host.request_file(&request("third", None, vec![database("three")]));
    let third_grant = host.temp.path().join("third-grant.json");
    let third_grant = third_grant.to_str().unwrap();
    let printed = value(host.run(&["acquire", &third, "--grant-out", third_grant, "--json"]));
    assert_eq!(printed["grant_path"], third_grant);
    assert!(printed["lease"]["lease_id"].is_string());
    assert!(printed.get("ownership_token").is_none());

    let fourth = host.request_file(&request("fourth", None, vec![database("four")]));
    let printed = value(host.run(&["acquire", &fourth, "--json"]));
    assert!(printed["ownership_token"].is_string());
}

#[test]
fn contention_exits_75_with_json_and_keeps_stdout_empty_without_it() {
    let host = Host::new();
    host.coordinator()
        .acquire(&request("holder", None, vec![database("main")]))
        .unwrap();
    let wanted = host.request_file(&request("wanted", None, vec![database("main")]));
    let advice = json!({
        "type": "resource_contention_advice",
        "schema": "aethyme.resource-contention-advice/v1",
        "reason": "resource_contention_memory_pressure_unproven",
        "observation": "unavailable",
        "report": null,
        "next_action": "aethyme broker advanced resources pressure --json",
        "cleanup_authorized": false,
    });
    let advised = |output: &Output| {
        stderr(output)
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .any(|line| line == advice)
    };

    let output = host.run(&["acquire", &wanted, "--json"]);
    assert_eq!(output.status.code(), Some(75), "{}", stderr(&output));
    let failure: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(failure["code"], "resource_contention");
    assert_eq!(failure["retryable"], true);
    assert_eq!(failure["request_id"], "wanted");
    assert_eq!(failure["conflicts"][0]["resource_key"], "database");
    assert!(advised(&output), "{}", stderr(&output));

    let output = host.run(&["acquire", &wanted]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "");
    assert!(advised(&output), "{}", stderr(&output));
    assert!(stderr(&output).contains("\nError: "), "{}", stderr(&output));

    let output = host.run(&["run", &wanted, "--json", "--", "true"]);
    assert_eq!(output.status.code(), Some(75), "{}", stderr(&output));
    assert!(advised(&output), "{}", stderr(&output));
    assert!(
        stderr(&output)
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .any(|line| line["request_id"] == "wanted" && line["code"] == "resource_contention"),
        "{}",
        stderr(&output)
    );

    let output = host.run(&["run", &wanted, "--", "true"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(advised(&output), "{}", stderr(&output));
}

#[test]
fn run_passes_on_the_child_exit_and_reports_a_failed_cleanup_as_70() {
    let host = Host::new();
    let ok = host.request_file(&request("ok", None, vec![database("one")]));
    let output = host.run(&["run", &ok, "--", "true"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output)
            .contains("resource run: child=0 cleanup=not-requested final=released phases_ms=["),
        "{}",
        stderr(&output)
    );

    let child = host.request_file(&request("child", None, vec![database("two")]));
    let output = host.run(&["run", &child, "--", "sh", "-c", "exit 3"]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));

    let cleanup = host.request_file(&request("cleanup", None, vec![database("three")]));
    let output = host.run(&["run", &cleanup, "--cleanup-command", "exit 9", "--", "true"]);
    assert_eq!(output.status.code(), Some(70), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("resource run: child=0 cleanup=9 final=quarantined"),
        "{}",
        stderr(&output)
    );

    let timed = host.request_file(&request("timed", None, vec![database("four")]));
    let output = host.run(&["run", &timed, "--json", "--", "true"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let report: Value = serde_json::from_str(stderr(&output).lines().last().unwrap()).unwrap();
    assert_eq!(report["child_exit_code"], 0);
    assert!(report["phase_timings_ms"].is_object());
}

#[test]
fn list_shows_leases_and_the_requests_waiting_behind_them() {
    let host = Host::new();
    assert_eq!(
        succeeded(host.run(&["list"])),
        "No active or quarantined host resource leases.\n"
    );
    let holder = host
        .coordinator()
        .acquire(&request("holder", None, vec![database("main"), workers(1)]))
        .unwrap();
    let lease = host.lease(&holder.lease.lease_id);
    assert_eq!(succeeded(host.run(&["list"])), rendered(&lease));

    let mut listed = None;
    host.coordinator()
        .acquire_with_wait(
            &request("queued", None, vec![database("main"), workers(2)]),
            std::time::Duration::from_secs(600),
            |_| {
                if listed.is_none() {
                    listed = Some(succeeded(host.run(&["list"])));
                    host.coordinator()
                        .release(
                            &holder.lease.lease_id,
                            holder.lease.generation,
                            &holder.ownership_token,
                        )
                        .unwrap();
                }
            },
        )
        .unwrap();
    let listed = listed.unwrap();
    let (leases, waiting) = listed
        .split_once("Waiting requests (arrival order):\n")
        .unwrap();
    assert_eq!(leases, rendered(&lease));
    assert!(waiting.starts_with("  queued position "), "{waiting}");
    assert!(waiting.contains(", skipped "), "{waiting}");
    assert!(waiting.contains("exclusive_key main"), "{waiting}");
    assert!(waiting.contains("capacity tests:2/4"), "{waiting}");
}

#[test]
fn reap_previews_and_then_reclaims_a_dead_holder() {
    let host = Host::new();
    let mut coordinator = host.coordinator();
    let unverifiable = coordinator
        .acquire(&request(
            "unverifiable",
            Some(u32::MAX),
            vec![database("kept")],
        ))
        .unwrap();
    coordinator
        .quarantine(
            &unverifiable.lease.lease_id,
            unverifiable.lease.generation,
            &unverifiable.ownership_token,
        )
        .unwrap();
    // Last: any later write would quarantine a lease with a dead holder.
    coordinator
        .acquire(&request("dead", Some(DEAD_PID), vec![workers(2)]))
        .unwrap();

    let preview = value(host.reap(&["--dry-run", "--json"]));
    let candidate = &preview["candidates"][0];
    let kept = &preview["not_reaped"][0];
    assert_eq!(
        succeeded(host.reap(&["--dry-run"])),
        format!(
            "Dry run: 1 dead-holder lease(s); 2 capacity unit(s) could be reclaimed. No changes made.\n  lease {} generation {} pid {DEAD_PID} — 2 capacity unit(s), projected {}\n  lease {} retained — {}\nNamed resources remain quarantined. This preview stops no processes or containers.\n",
            text(&candidate["lease_id"]),
            candidate["generation"],
            text(&candidate["state"]),
            text(&kept["lease_id"]),
            text(&kept["reason"]),
        )
    );
    assert_eq!(
        succeeded(host.reap(&[])),
        format!(
            "Reaped 1 dead holder(s): 2 capacity unit(s) reclaimed, 1 lease(s) released, 0 lease(s) retained for cleanup.\n  lease {} generation {} pid {DEAD_PID} — reclaimed 2 capacity unit(s), {}\n  lease {} not reaped — {}\n",
            text(&candidate["lease_id"]),
            candidate["generation"],
            text(&candidate["state"]),
            text(&kept["lease_id"]),
            text(&kept["reason"]),
        )
    );
    assert_eq!(value(host.reap(&["--json"]))["dead_holders_seen"], 0);
}

#[test]
fn reconcile_releases_a_quarantined_lease_at_the_confirmed_generation() {
    let host = Host::new();
    let mut coordinator = host.coordinator();
    let mut ids = Vec::new();
    for name in ["text", "json"] {
        let grant = coordinator
            .acquire(&request(name, None, vec![database(name)]))
            .unwrap();
        coordinator
            .quarantine(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
            )
            .unwrap();
        ids.push(grant.lease.lease_id);
    }
    let generation = host.lease(&ids[0])["generation"].to_string();
    let printed = succeeded(host.run(&["reconcile", &ids[0], "--confirm", &generation]));
    assert_eq!(printed, rendered(&host.lease(&ids[0])));
    let generation = host.lease(&ids[1])["generation"].to_string();
    let printed = value(host.run(&["reconcile", &ids[1], "--confirm", &generation, "--json"]));
    assert_eq!(printed, host.lease(&ids[1]));
}

#[test]
fn artifact_run_refusals_leave_the_host_registry_absent() {
    let host = Host::new();
    refused(
        host.run(&["artifact-run", "target", "--", "true"]),
        "artifact-run requires --session <id>",
    );
    assert!(!Path::new(&host.state().join("host-resources.db")).exists());
}

#[test]
fn run_with_units_needs_no_request_file() {
    let host = Host::new();
    let output = host.run(&["run", "--units", "1", "--wait", "1m", "--", "true"]);
    succeeded(output);
    assert_eq!(value(host.run(&["list", "--json"])), json!([]), "released");
    refused(
        host.run(&["run", "--units", "7", "--", "true"]),
        "--units must be between 1 and 6",
    );
    refused(
        host.run(&["run", "request.json", "--units", "1", "--", "true"]),
        "resources run takes a request file or --units, not both",
    );
}

#[test]
fn memory_reports_the_guard_and_resume_holds_it_off() {
    let host = Host::new();
    let before = value(host.run(&["memory", "--json"]));
    assert_eq!(before["watching"], false);
    assert_eq!(before["paused"], json!([]));
    assert_eq!(before["hold_until_ms"], Value::Null);
    let after = value(host.run(&["memory", "resume", "--json"]));
    assert_eq!(after["resumed"], 0);
    assert!(after["hold_until_ms"].is_i64());
}
