//! `broker advanced console`, pinned by its exact output, exit codes, leases
//! and markers, in the order it refuses.
//!
//! Rows are seeded through `resources acquire` and hand-published markers, so
//! no console process has to stay up.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

mod common;

use aethyme_broker::{
    ConsoleIntegrationRelation, ConsoleMode, ConsoleRevision, ConsoleRuntimeMarker, GitRepo,
    HostResourceGrant, worktree_fingerprint,
};
use serde_json::{Value, json};

const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");
/// A pid no process can have, so its holder is always gone.
const DEAD_PID: u32 = i32::MAX as u32 - 1;
const RUN_USAGE: &str = "console run requires -- <command> [args...]";

struct Fixture {
    _temp: tempfile::TempDir,
    /// Canonical, as Git reports the checkout.
    root: PathBuf,
    state: PathBuf,
    scratch: PathBuf,
    /// The first of a block of ports this test process owns.
    port: u16,
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_string()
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

fn refused(output: Output, message: &str) {
    let errors = stderr(&output);
    assert_eq!(output.status.code(), Some(1), "{errors}");
    assert_eq!(stdout(&output), "");
    assert!(
        errors.ends_with(&format!("Error: {message}\n")),
        "expected {message:?}, got {errors:?}"
    );
}

fn pretty(value: &Value) -> String {
    format!("{}\n", serde_json::to_string_pretty(value).unwrap())
}

fn short(value: &str) -> &str {
    &value[..12.min(value.len())]
}

impl Fixture {
    /// `block` separates the ports of tests sharing one process.
    fn new(mode: &str, block: u16) -> Self {
        let temp = common::canonical_tempdir();
        let root = temp.path().join("repo");
        let state = temp.path().join("state");
        let scratch = temp.path().join("scratch");
        for directory in [&root.join(".aethyme"), &state, &scratch] {
            std::fs::create_dir_all(directory).unwrap();
        }
        // Past the blocks `console_cli` takes in the same hundred.
        let port = 20000 + (std::process::id() % 300) as u16 * 100 + 80 + block * 4;
        std::fs::write(
            root.join(".aethyme/config.toml"),
            format!(
                "[console]\nmode = '{mode}'\nport = {port}\nport_end = {}\n",
                port + 3
            ),
        )
        .unwrap();
        // What the commands themselves write must not make the checkout dirty.
        std::fs::write(
            root.join(".gitignore"),
            "/.aethyme/*\n!/.aethyme/config.toml\n",
        )
        .unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", "init"]);
        git(&root, &["branch", "aethyme/integration"]);
        Self {
            _temp: temp,
            root,
            state,
            scratch,
            port,
        }
    }

    fn command(&self, cwd: &Path, args: &[&str]) -> Command {
        let mut command = common::broker_cli(CLI, args);
        command
            .current_dir(cwd)
            .env("AETHYME_HOST_STATE_DIR", &self.state);
        command
    }

    fn console_in(&self, cwd: &Path, args: &[&str]) -> Output {
        let mut full = vec!["advanced", "console"];
        full.extend_from_slice(args);
        self.command(cwd, &full).output().unwrap()
    }

    fn console(&self, args: &[&str]) -> Output {
        self.console_in(&self.root, args)
    }

    fn status_json(&self) -> Value {
        serde_json::from_str(&succeeded(self.console(&["status", "--json"]))).unwrap()
    }

    fn repository(&self) -> String {
        self.status_json()["identity"]["repository"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn head(&self) -> String {
        git(&self.root, &["rev-parse", "HEAD"])
    }

    /// Hold a console bundle without running anything.
    fn acquire(
        &self,
        name: &str,
        repository: &str,
        worktree_fingerprint: &str,
        holder_pid: Option<u32>,
        port: u16,
    ) -> HostResourceGrant {
        let request = self.scratch.join(format!("{name}.json"));
        let grant = self.scratch.join(format!("{name}.grant.json"));
        let mut body = json!({
            "schema_version": 1,
            "request_id": name,
            "repository": repository,
            "worktree_fingerprint": worktree_fingerprint,
            "run_id": name,
            "ttl_seconds": 600,
            "resources": [
                {"key": "console", "kind": "exclusive_key", "name": format!("console:{name}")},
                {"key": "port", "kind": "tcp_port", "start": port, "end": port}
            ]
        });
        if let Some(pid) = holder_pid {
            body["holder_pid"] = json!(pid);
        }
        std::fs::write(&request, body.to_string()).unwrap();
        succeeded(
            self.command(
                &self.root,
                &[
                    "advanced",
                    "resources",
                    "acquire",
                    request.to_str().unwrap(),
                    "--grant-out",
                    grant.to_str().unwrap(),
                ],
            )
            .output()
            .unwrap(),
        );
        serde_json::from_slice(&std::fs::read(grant).unwrap()).unwrap()
    }

    fn leases(&self) -> Vec<Value> {
        let output = succeeded(
            self.command(
                &self.root,
                &["advanced", "resources", "list", "--all", "--json"],
            )
            .output()
            .unwrap(),
        );
        serde_json::from_str::<Value>(&output)
            .unwrap()
            .as_array()
            .unwrap()
            .clone()
    }

    fn lease_states(&self) -> Vec<String> {
        self.leases()
            .iter()
            .map(|lease| lease["state"].as_str().unwrap().to_string())
            .filter(|state| state != "released")
            .collect()
    }

    /// Publish a marker for `grant`, as `console run` would.
    fn marker(
        &self,
        grant: &HostResourceGrant,
        worktree: &Path,
        canonical: bool,
        parallel: bool,
        dirty: bool,
    ) -> (PathBuf, ConsoleRuntimeMarker) {
        let head = self.head();
        let marker = ConsoleRuntimeMarker::for_grant(
            grant,
            &grant.lease.repository,
            worktree,
            ConsoleMode::Singular,
            canonical,
            parallel,
            &ConsoleRevision {
                branch: "served".into(),
                commit: head.clone(),
                dirty,
                integration_branch: "aethyme/integration".into(),
                integration_head: Some(head),
                integration_relation: ConsoleIntegrationRelation::Behind,
                ahead_commits: 1,
                behind_commits: 2,
            },
        )
        .unwrap();
        let directory = self.state.join("console-markers");
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join(format!("console-{}.json", marker.marker_digest));
        std::fs::write(&path, serde_json::to_vec_pretty(&marker).unwrap()).unwrap();
        (path, marker)
    }

    fn markers(&self) -> usize {
        std::fs::read_dir(self.state.join("console-markers"))
            .map(|entries| entries.count())
            .unwrap_or(0)
    }

    /// The header `status` prints above the running consoles.
    fn header(&self, checkout: &Path, label: &str, branch: &str, revision: &str) -> String {
        format!(
            "Console mode: singular\nCanonical checkout: {}\nThis checkout: {} ({label})\n\
             Current revision: {branch} @ {} ({revision})\n",
            self.root.display(),
            checkout.display(),
            short(&self.head()),
        )
    }
}

#[test]
fn status_without_consoles_prints_this_checkout_and_its_revision() {
    let fixture = Fixture::new("singular", 0);
    let head = fixture.head();
    let current = format!("clean, integration: current @ {}", short(&head));
    let expected = format!(
        "{}Running consoles: none\n",
        fixture.header(&fixture.root, "canonical", "main", &current)
    );
    assert_eq!(succeeded(fixture.console(&[])), expected);
    assert_eq!(succeeded(fixture.console(&["status"])), expected);
    assert_eq!(succeeded(fixture.console(&["list"])), expected);

    let linked = fixture.scratch.join("linked");
    git(
        &fixture.root,
        &[
            "worktree",
            "add",
            "-q",
            linked.to_str().unwrap(),
            "-b",
            "side",
        ],
    );
    git(&fixture.root, &["branch", "-D", "aethyme/integration"]);
    std::fs::write(linked.join("untracked"), "x").unwrap();
    assert_eq!(
        succeeded(fixture.console_in(&linked, &["status"])),
        format!(
            "{}Running consoles: none\n",
            fixture.header(
                &linked,
                "agent worktree — not canonical",
                "side",
                "dirty, integration: unavailable (ref unavailable)"
            )
        )
    );
}

/// One live canonical console with a marker, one dead unmarked one, and one
/// whose checkout is gone.
struct Running {
    repository: String,
    /// The lease, its marker and the pid it recorded, per seeded console.
    consoles: Vec<(
        HostResourceGrant,
        Option<(PathBuf, ConsoleRuntimeMarker)>,
        Option<u32>,
    )>,
}

fn running(fixture: &Fixture) -> Running {
    let repository = fixture.repository();
    let canonical = worktree_fingerprint(&fixture.root);
    let alive = std::process::id();

    let serving = fixture.acquire(
        "serving",
        &repository,
        &canonical,
        Some(alive),
        fixture.port,
    );
    let serving_marker = fixture.marker(&serving, &fixture.root, true, true, false);
    let removed = fixture.acquire("removed", &repository, "short", None, fixture.port + 2);
    let removed_marker = fixture.marker(
        &removed,
        &fixture.scratch.join("removed-checkout"),
        false,
        false,
        true,
    );
    // A console of another repository is not listed.
    fixture.acquire("foreign", "someone-else", "x", None, fixture.port + 3);
    // Last: any later write would quarantine a lease with a dead holder.
    let gone = fixture.acquire(
        "gone",
        &repository,
        "other-worktree-fingerprint",
        Some(DEAD_PID),
        fixture.port + 1,
    );
    Running {
        repository,
        consoles: vec![
            (serving, Some(serving_marker), Some(alive)),
            (gone, None, Some(DEAD_PID)),
            (removed, Some(removed_marker), None),
        ],
    }
}

/// The seeded consoles in the order the inventory lists them.
fn listed<'a>(
    fixture: &Fixture,
    seeded: &'a Running,
) -> Vec<&'a (
    HostResourceGrant,
    Option<(PathBuf, ConsoleRuntimeMarker)>,
    Option<u32>,
)> {
    fixture
        .leases()
        .iter()
        .filter_map(|lease| {
            seeded
                .consoles
                .iter()
                .find(|(grant, _, _)| lease["lease_id"] == json!(grant.lease.lease_id))
        })
        .collect()
}

#[test]
fn status_lists_each_console_with_its_marker_and_staleness() {
    let fixture = Fixture::new("singular", 1);
    let seeded = running(&fixture);
    let head = fixture.head();
    let canonical = worktree_fingerprint(&fixture.root);
    let current = format!("clean, integration: current @ {}", short(&head));
    let mut expected = fixture.header(&fixture.root, "canonical", "main", &current);
    expected.push_str("Running consoles: 3\n");
    for (grant, marker, pid) in listed(&fixture, &seeded) {
        let lease = &grant.lease;
        let name = lease.request_id.as_str();
        let port = fixture.port
            + match name {
                "serving" => 0,
                "gone" => 1,
                _ => 2,
            };
        let pid = pid.map_or_else(|| "-".to_string(), |pid| pid.to_string());
        let (fingerprint, place) = match name {
            "serving" => (short(&canonical), " (canonical)"),
            "gone" => ("other-worktr", " (worktree)"),
            _ => ("short", " (worktree)"),
        };
        let revision = match name {
            "serving" => format!("served @ {} [parallel]", short(&head)),
            "removed" => format!("served @ {} (dirty)", short(&head)),
            _ => "marker missing".to_string(),
        };
        let checkout = match name {
            "serving" => "present",
            "gone" => "unknown",
            _ => "missing",
        };
        assert_eq!(marker.is_some(), name != "gone");
        expected.push_str(&format!(
            "  active     lease {} port {port:<6} pid {pid:<8} {fingerprint}{place} — {revision} \
             [checkout {checkout}]\n",
            short(&lease.lease_id)
        ));
        let reason = match name {
            "gone" => Some("holder_gone"),
            "removed" => Some("worktree_missing"),
            _ => None,
        };
        if let Some(reason) = reason {
            expected.push_str(&format!(
                "    stale: {reason}; stop with: aethyme broker advanced console stop {}\n",
                lease.lease_id
            ));
        }
    }
    assert_eq!(succeeded(fixture.console(&["status"])), expected);
}

#[test]
fn status_json_reports_identity_and_every_row_field() {
    let fixture = Fixture::new("singular", 2);
    let seeded = running(&fixture);
    let head = fixture.head();
    let canonical = worktree_fingerprint(&fixture.root);
    let rows: Vec<Value> = listed(&fixture, &seeded)
        .into_iter()
        .map(|(grant, marker, pid)| {
            let lease = &grant.lease;
            let name = lease.request_id.as_str();
            let port = fixture.port
                + match name {
                    "serving" => 0,
                    "gone" => 1,
                    _ => 2,
                };
            let record = marker.as_ref().map(|(_, marker)| marker);
            let revision = record.map(|marker| {
                json!({
                    "branch": marker.branch,
                    "commit": marker.commit,
                    "dirty": marker.dirty,
                    "integration_branch": marker.integration_branch,
                    "integration_head": marker.integration_head,
                    "integration_relation": marker.integration_relation,
                    "ahead_commits": marker.ahead_commits,
                    "behind_commits": marker.behind_commits,
                })
            });
            let (checkout, alive, reasons): (&str, Option<bool>, Vec<&str>) = match name {
                "serving" => ("present", Some(true), vec![]),
                "gone" => ("unknown", Some(false), vec!["holder_gone"]),
                _ => ("missing", None, vec!["worktree_missing"]),
            };
            json!({
                "lease_id": lease.lease_id,
                "port": port.to_string(),
                "worktree_fingerprint": lease.worktree_fingerprint,
                "canonical": name == "serving",
                "parallel": name == "serving",
                "worktree": record.map(|marker| marker.worktree.clone()),
                "branch": record.map(|marker| marker.branch.clone()),
                "commit": record.map(|marker| marker.commit.clone()),
                "dirty": record.map(|marker| marker.dirty),
                "integration_branch": record.map(|marker| marker.integration_branch.clone()),
                "integration_head": record.and_then(|marker| marker.integration_head.clone()),
                "integration_relation": record.map(|marker| marker.integration_relation),
                "ahead_commits": record.map(|marker| marker.ahead_commits),
                "behind_commits": record.map(|marker| marker.behind_commits),
                "revision": revision,
                "marker": marker.as_ref().map(|(path, marker)| json!({
                    "path": path,
                    "digest": marker.marker_digest,
                })),
                "state": "active",
                "holder_pid": pid,
                "holder_alive": alive,
                "checkout": checkout,
                "stale": !reasons.is_empty(),
                "stale_reasons": reasons,
                "stop_command": (name != "serving").then(|| format!(
                    "aethyme broker advanced console stop {}",
                    lease.lease_id
                )),
                "expires_at": lease.expires_at,
            })
        })
        .collect();
    assert_eq!(
        succeeded(fixture.console(&["list", "--json"])),
        pretty(&json!({
            "identity": {
                "repository": seeded.repository,
                "mode": "singular",
                "worktree_fingerprint": canonical,
                "canonical": true,
                "branch": "main",
                "commit": head,
                "dirty": false,
                "integration_branch": "aethyme/integration",
                "integration_head": head,
                "integration_relation": "current",
                "ahead_commits": 0,
                "behind_commits": 0,
            },
            "canonical_checkout": fixture.root,
            "this_checkout": fixture.root,
            "stale_count": 2,
            "running": rows,
        }))
    );
}

#[test]
fn plan_prints_what_it_would_reserve_and_what_blocks_it() {
    let fixture = Fixture::new("singular", 3);
    let render = |args: &[&str]| -> (Value, String) {
        let mut json_args = args.to_vec();
        json_args.push("--json");
        let plan: Value = serde_json::from_str(&succeeded(fixture.console(&json_args))).unwrap();
        let availability = if plan["available"] == json!(true) {
            "available"
        } else {
            "blocked"
        };
        let mut text =
            format!("Console plan (singular) — {availability} (advisory; run is authoritative)\n");
        for allocation in plan["proposed"].as_array().unwrap() {
            text.push_str(&format!(
                "  proposed {:<12} {:<14} {}\n",
                allocation["key"].as_str().unwrap(),
                allocation["kind"].as_str().unwrap(),
                allocation["value"].as_str().unwrap()
            ));
        }
        for conflict in plan["conflicts"].as_array().unwrap() {
            text.push_str(&format!(
                "  conflict {:<12} {}\n",
                conflict["resource_key"].as_str().unwrap(),
                conflict["reason"].as_str().unwrap()
            ));
        }
        (plan, text)
    };

    let (plan, text) = render(&["plan"]);
    assert_eq!(plan["allow_parallel"], false);
    assert_eq!(plan["available"], true);
    assert_eq!(plan["proposed"].as_array().unwrap().len(), 2);
    assert_eq!(succeeded(fixture.console(&["plan"])), text);
    let (parallel, _) = render(&["plan", "--allow-parallel"]);
    assert_eq!(parallel["allow_parallel"], true);

    fixture.acquire("holder", "someone-else", "x", None, fixture.port);
    let (blocked, text) = render(&["plan"]);
    assert_eq!(blocked["available"], false);
    assert!(!blocked["conflicts"].as_array().unwrap().is_empty());
    assert_eq!(succeeded(fixture.console(&["plan"])), text);
}

#[test]
fn an_unmanaged_repository_plans_nothing_and_runs_past_a_bad_wait() {
    let fixture = Fixture::new("unmanaged", 4);
    assert_eq!(
        succeeded(fixture.console(&["plan"])),
        "Console mode: unmanaged — nothing is reserved and nothing is coordinated.\n"
    );
    assert_eq!(
        succeeded(fixture.console(&["plan", "--json"])),
        pretty(&json!({"mode": "unmanaged", "action": "plan", "reserved": null}))
    );
    // `--wait` is only read for a managed console.
    let output = fixture.console(&["run", "--wait", "soon", "--", "/bin/sh", "-c", "exit 0"]);
    assert!(
        stderr(&output).ends_with("console: unmanaged mode — no lease, no port reservation\n"),
        "{}",
        stderr(&output)
    );
    succeeded(output);
    refused(fixture.console(&["run"]), RUN_USAGE);
}

#[test]
fn refusals_come_in_order_checkout_then_action_then_arguments() {
    let fixture = Fixture::new("singular", 5);
    let outside = fixture.scratch.clone();
    let error = GitRepo::discover(&outside).err().unwrap();
    refused(
        fixture.console_in(&outside, &["restart"]),
        &format!("console requires a git checkout: {error}"),
    );
    refused(
        fixture.console(&["restart"]),
        "unknown console action \"restart\"; expected status, list, plan, run, or stop",
    );
    refused(fixture.console(&["run", "--wait", "soon"]), RUN_USAGE);
    refused(
        fixture.console(&["run", "--wait", "soon", "--", "/bin/sh", "-c", "exit 0"]),
        "duration must use ms, s, m, or h (for example 30m)",
    );
    refused(
        fixture.console(&["stop"]),
        "console stop requires <lease-id>; `aethyme broker advanced console status` lists them",
    );
    assert!(fixture.lease_states().is_empty());
}

#[test]
fn run_reports_the_marker_and_the_outcome_as_text() {
    let fixture = Fixture::new("singular", 6);
    let copy = fixture.scratch.join("marker-path");
    let script = format!(
        "printf %s \"$AETHYME_CONSOLE_MARKER\" > '{}'",
        copy.display()
    );
    let output = fixture.console(&["run", "--wait", "1s", "--", "/bin/sh", "-c", &script]);
    let errors = stderr(&output);
    assert_eq!(succeeded(output), "");
    let marker = std::fs::read_to_string(copy).unwrap();
    let lines: Vec<&str> = errors.lines().collect();
    assert_eq!(lines.len(), 4, "{errors}");
    assert!(
        lines[0].starts_with("console: granted lease ")
            && lines[0].contains(" generation 1 after "),
        "{errors}"
    );
    assert_eq!(
        lines[1],
        format!(
            "console: source={} branch=main commit={} dirty=no canonical=yes integration=current \
             port={} marker={marker}",
            fixture.root.display(),
            fixture.head(),
            fixture.port
        )
    );
    assert_eq!(lines[2], "console: released resource bundle");
    assert!(
        lines[3].starts_with("console: child=0 final=released phases_ms=[child_execution="),
        "{errors}"
    );
    let phases: Vec<&str> = lines[3]
        .split_once('[')
        .unwrap()
        .1
        .trim_end_matches(']')
        .split(' ')
        .map(|item| item.split('=').next().unwrap())
        .collect();
    assert_eq!(
        phases,
        [
            "child_execution",
            "child_spawn",
            "environment_preparation",
            "lease_finalization",
            "resource_acquisition"
        ]
    );
    assert_eq!(fixture.markers(), 0);
    assert!(fixture.lease_states().is_empty());
}

#[test]
fn run_json_writes_one_event_per_line_on_stderr() {
    let fixture = Fixture::new("singular", 7);
    let copy = fixture.scratch.join("marker.json");
    let path_copy = fixture.scratch.join("marker-path");
    let script = format!(
        "cp \"$AETHYME_CONSOLE_MARKER\" '{}' && printf %s \"$AETHYME_CONSOLE_MARKER\" > '{}' \
         && test -n \"$AETHYME_CONSOLE_MARKER_DIGEST\"",
        copy.display(),
        path_copy.display()
    );
    let output = fixture.console(&["run", "--json", "--", "/bin/sh", "-c", &script]);
    let errors = stderr(&output);
    assert_eq!(succeeded(output), "");
    let marker: ConsoleRuntimeMarker =
        serde_json::from_slice(&std::fs::read(copy).unwrap()).unwrap();
    let path = std::fs::read_to_string(path_copy).unwrap();
    let lines: Vec<&str> = errors.lines().collect();
    assert_eq!(lines.len(), 4, "{errors}");
    let granted: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(granted["type"], "console_run_event");
    assert_eq!(granted["request_id"], json!(marker.request_id));
    assert_eq!(
        lines[1],
        json!({
            "type": "console_marker",
            "marker": {
                "path": path,
                "digest": marker.marker_digest,
                "repository": marker.repository,
                "branch": marker.branch,
                "commit": marker.commit,
                "dirty": marker.dirty,
                "worktree": marker.worktree,
                "port": marker.port,
                "canonical": marker.canonical,
                "parallel": marker.parallel,
                "integration_branch": marker.integration_branch,
                "integration_head": marker.integration_head,
                "integration_relation": marker.integration_relation,
                "ahead_commits": marker.ahead_commits,
                "behind_commits": marker.behind_commits,
            },
        })
        .to_string()
    );
    assert_eq!(
        lines[2],
        json!({
            "type": "console_run_event",
            "request_id": marker.request_id,
            "message": "released resource bundle",
        })
        .to_string()
    );
    let report: Value = serde_json::from_str(lines[3]).unwrap();
    assert_eq!(report["request_id"], json!(marker.request_id));
    assert_eq!(report["child_exit_code"], 0);
    assert_eq!(report["final_lease_state"], "released");
    assert_eq!(report["phase_timings_ms"].as_object().unwrap().len(), 5);
}

#[test]
fn run_exits_with_the_child_code_or_seventy_when_the_lease_is_not_released() {
    let fixture = Fixture::new("singular", 8);
    let child = fixture.console(&["run", "--", "/bin/sh", "-c", "exit 7"]);
    assert_eq!(child.status.code(), Some(7), "{}", stderr(&child));
    assert!(stderr(&child).contains("console: child=7 final=released"));
    assert_eq!(fixture.markers(), 0);
    assert!(fixture.lease_states().is_empty());

    let cleanup = fixture.console(&[
        "run",
        "--cleanup-command",
        "exit 3",
        "--",
        "/bin/sh",
        "-c",
        "exit 0",
    ]);
    assert_eq!(cleanup.status.code(), Some(70), "{}", stderr(&cleanup));
    assert!(stderr(&cleanup).contains("console: child=0 final=quarantined"));
    assert_eq!(fixture.markers(), 0);
    assert_eq!(fixture.lease_states(), ["quarantined"]);
}

#[test]
fn run_removes_its_marker_when_the_command_cannot_start() {
    let fixture = Fixture::new("singular", 9);
    let program = fixture.scratch.join("absent");
    let program = program.to_str().unwrap();
    refused(
        fixture.console(&["run", "--", program]),
        &format!(
            "cannot start supervised command {program:?}: No such file or directory (os error 2)"
        ),
    );
    assert_eq!(fixture.markers(), 0);
}

#[test]
fn run_says_when_the_stopped_console_marker_cannot_be_removed() {
    let fixture = Fixture::new("singular", 10);
    let copy = fixture.scratch.join("marker-path");
    let script = format!(
        "printf %s \"$AETHYME_CONSOLE_MARKER\" > '{}' && rm \"$AETHYME_CONSOLE_MARKER\" && \
         mkdir \"$AETHYME_CONSOLE_MARKER\"",
        copy.display()
    );
    let output = fixture.console(&["run", "--", "/bin/sh", "-c", &script]);
    let errors = stderr(&output);
    assert_eq!(output.status.code(), Some(1), "{errors}");
    let marker = std::fs::read_to_string(copy).unwrap();
    assert!(
        errors.contains(&format!(
            "Error: console stopped but could not remove runtime marker {marker}: "
        )),
        "{errors}"
    );
    // The refusal comes before the report.
    assert!(!errors.contains("console: child="), "{errors}");
}

#[test]
fn a_contended_run_names_what_holds_the_console() {
    let fixture = Fixture::new("singular", 11);
    let repository = fixture.repository();
    // Another repository holds the port: there is no console to name, so the
    // conflicting resources are listed instead.
    let foreign = fixture.acquire("foreign", "someone-else", "x", None, fixture.port);
    let plan: Value =
        serde_json::from_str(&succeeded(fixture.console(&["plan", "--json"]))).unwrap();
    let mut message = String::from("a console is already running for this repository");
    for conflict in plan["conflicts"].as_array().unwrap() {
        message.push_str(&format!(
            "\n  {} {}",
            conflict["resource_key"].as_str().unwrap(),
            conflict["reason"].as_str().unwrap()
        ));
    }
    assert!(message.contains('\n'), "{plan}");
    refused(
        fixture.console(&["run", "--", "/bin/sh", "-c", "exit 0"]),
        &message,
    );
    assert_eq!(foreign.lease.repository, "someone-else");

    fixture.acquire("mine", &repository, "y", None, fixture.port + 1);
    fixture.acquire(
        "mine-too",
        &repository,
        "z",
        Some(DEAD_PID),
        fixture.port + 2,
    );
    let status = fixture.status_json();
    let mut message = String::from("a console is already running for this repository");
    for row in status["running"].as_array().unwrap() {
        let pid = row["holder_pid"]
            .as_u64()
            .map_or_else(|| "-".to_string(), |pid| pid.to_string());
        message.push_str(&format!(
            "\n  port {} pid {pid} (aethyme broker advanced console status)",
            row["port"].as_str().unwrap()
        ));
    }
    refused(
        fixture.console(&["run", "--", "/bin/sh", "-c", "exit 0"]),
        &message,
    );
    assert_eq!(fixture.markers(), 0);
}
