//! Reaching a hub: each way it fails has its own reason, and the hub that
//! resolves configuration itself is never sent a command.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::open_attach::{ByNameFailure, open_by_name};
use super::*;

fn paths() -> (tempfile::TempDir, HubPaths) {
    let dir = tempfile::tempdir().unwrap();
    let paths = HubPaths::new(&dir.path().canonicalize().unwrap());
    (dir, paths)
}

/// Paths under a file, which no socket can be reached through.
fn unreachable() -> (tempfile::NamedTempFile, HubPaths) {
    let file = tempfile::NamedTempFile::new().unwrap();
    let paths = HubPaths::new(&file.path().canonicalize().unwrap());
    (file, paths)
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

fn route() -> ByNameRoute {
    ByNameRoute {
        name: "server".into(),
        scope: Scope::Host,
        repo_root: None,
        from_worktree: false,
    }
}

#[test]
fn each_way_of_not_reaching_a_hub_has_its_reason() {
    let (_file, paths_under_file) = unreachable();
    let reason = connect_or_start(&paths_under_file, soon()).unwrap_err();
    assert_eq!(reason, "hub_unreachable:NotADirectory");

    let (_dir, paths) = paths();
    assert_eq!(
        wait_for_socket(&paths, Instant::now()).unwrap_err(),
        "hub_start_timeout"
    );
    // Another client is starting the hub: this one gives up, and starts none.
    let lock = transport::private_coordination_file(&paths.startup_lock).unwrap();
    let _claim = ExclusiveFileLock::try_acquire(lock).unwrap().unwrap();
    assert_eq!(
        connect_or_start(&paths, Instant::now()).unwrap_err(),
        "hub_start_busy"
    );
}

#[test]
fn a_hub_asked_by_name_answers_or_says_why_not() {
    for (answer, expected) in [
        (json!({"ok": true}), "accepted"),
        (
            json!({"ok": false, "reason": "by_name_unsupported"}),
            "unsupported",
        ),
        (
            json!({"ok": false, "reason": "sandboxed_peer"}),
            "sandboxed_peer",
        ),
    ] {
        let (_dir, paths) = paths();
        let listener = UnixListener::bind(&paths.socket).unwrap();
        let hub = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut hello = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut hello)
                .unwrap();
            stream.write_all(format!("{answer}\n").as_bytes()).unwrap();
            serde_json::from_str::<Value>(&hello).unwrap()
        });
        let outcome = match open_by_name(&paths, &route(), soon()) {
            Ok(_) => "accepted".to_string(),
            Err(ByNameFailure::Unsupported) => "unsupported".to_string(),
            Err(ByNameFailure::Refused(reason)) => reason,
        };
        assert_eq!(outcome, expected);
        let hello = hub.join().unwrap();
        assert_eq!(hello["op"], "attach_by_name");
        assert!(
            hello.get("argv").is_none() && hello.get("env").is_none(),
            "{hello}"
        );
    }
    let (_file, paths) = unreachable();
    assert!(matches!(
        open_by_name(&paths, &route(), soon()),
        Err(ByNameFailure::Refused(reason)) if reason == "hub_unreachable:NotADirectory"
    ));
}

#[test]
fn the_hub_gets_no_more_of_the_environment_than_it_needs() {
    let names: Vec<String> = hub_environment()
        .into_iter()
        .filter_map(|(name, _)| name.into_string().ok())
        .collect();
    assert!(names.iter().any(|name| name == "PATH"), "{names:?}");
    // The test runner always sets this one, as an agent sets its own.
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    assert!(
        !names.iter().any(|name| name.starts_with("CARGO")),
        "{names:?}"
    );
}
