//! The bypass scan never says "none" without having looked, and counts a
//! server that runs without `connect`.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::mcp::bypass::{self, BUDGET};
use crate::mcp::managed::{ArgsMode, MatchEntry, MatchSet, RepairMode};

fn set(executable: &str) -> MatchSet {
    MatchSet {
        entries: vec![MatchEntry {
            name: "watched".into(),
            packages: Vec::new(),
            executables: vec![executable.into()],
            repair: RepairMode::Auto,
            args: ArgsMode::Caller,
            version: None,
            base_args: Vec::new(),
            replaceable: true,
        }],
    }
}

const SERVER_ENV: &str = "AETHYME_TEST_BYPASS_SERVER";
const SERVER: &str = "mcp::safety_tests::bypass_tests::server_process";

/// Not a test of its own: it does nothing unless [`Server`] started it.
#[test]
fn server_process() {
    if std::env::var_os(SERVER_ENV).is_none() {
        return;
    }
    // Written past the harness's capture, so the parent sees it.
    std::io::stderr().write_all(b"ready\n").unwrap();
    std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink()).unwrap();
}

/// This test binary running under `name` until its stdin closes. Not a system
/// program: macOS hides the environment of Apple's own binaries, markers
/// included.
struct Server(Child);

impl Server {
    /// Returns once the server runs under `name`.
    fn start(name: &str, marker: Option<&str>) -> Self {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .arg0(name)
            .args(["--exact", SERVER, "--nocapture"])
            .env(SERVER_ENV, "1")
            .env_remove("AETHYME_MCP_CONNECT")
            .env_remove("AETHYME_MCP_FALLBACK")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if let Some(marker) = marker {
            command.env(marker, "watched");
        }
        let mut server = Self(command.spawn().unwrap());
        let mut errors = BufReader::new(server.0.stderr.as_mut().unwrap()).lines();
        assert!(
            errors.any(|line| line.unwrap() == "ready"),
            "the server ended before it was ready"
        );
        server
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _reaped = self.0.wait();
    }
}

#[test]
fn a_scan_without_time_to_look_is_inconclusive_and_nothing_managed_needs_none() {
    let report = bypass::scan(&set("aethyme-test-none"), None, Duration::ZERO);
    assert_eq!(report.state, "inconclusive");
    assert!(
        report
            .reason
            .as_deref()
            .is_some_and(|why| why.contains("within")),
        "{report:?}"
    );
    assert_eq!((report.processes_scanned, report.total()), (0, 0));

    let report = bypass::scan(&MatchSet::default(), None, Duration::ZERO);
    assert_eq!((report.state, report.reason.clone()), ("complete", None));
    assert_eq!(report.processes_scanned, 0);
}

#[test]
fn running_servers_are_counted_by_how_they_started_and_only_counts_are_recorded() {
    let name = format!("aethyme-test-server-{}", std::process::id());
    let _direct = Server::start(&name, None);
    let _connected = Server::start(&name, Some("AETHYME_MCP_CONNECT"));
    let _fallback = Server::start(&name, Some("AETHYME_MCP_FALLBACK"));
    let host = tempfile::tempdir().unwrap();
    // The production budget is short for a loaded test machine.
    let report = bypass::scan(&set(&name), Some(host.path()), BUDGET * 30);
    let entry = &report.entries[0];
    assert_eq!(
        (entry.processes, entry.via_connect, entry.fallback),
        (1, 1, 1),
        "{report:?}"
    );
    assert_eq!(entry.matched[&name], 1);
    assert!(report.processes_scanned >= 3);

    bypass::record(host.path(), &report);
    let text = std::fs::read_to_string(host.path().join("events.jsonl")).unwrap();
    let event: serde_json::Value = serde_json::from_str(text.trim()).unwrap();
    assert_eq!(event["command"], "bypass");
    assert_eq!(event["outcome"], report.state);
    assert_eq!(event["phases_ms"]["bypassing"], 1);
    assert_eq!(event["phases_ms"]["via_connect"], 1);
    assert_eq!(event["phases_ms"]["fallback"], 1);
    assert!(!text.contains(&name), "a command line was recorded: {text}");
}
