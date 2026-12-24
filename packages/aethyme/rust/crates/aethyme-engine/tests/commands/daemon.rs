//! `aethyme-engine-cli daemon <serve|start|stop|status>`.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::process::Command;

use super::fixture::*;

/// The daemon's files are named after the engine's build identity.
fn identity() -> String {
    let banner = ok(&engine(&["--version"]));
    banner
        .trim()
        .strip_prefix("aethyme-engine-cli ")
        .and_then(|rest| rest.split(" build_date=").next())
        .unwrap_or_else(|| panic!("{banner}"))
        .to_string()
}

fn daemon(action: &str, repo: &Fixture) -> std::process::Output {
    engine(&["daemon", action, "--repo", repo.path()])
}

#[test]
fn daemon_arguments_are_checked_before_anything_runs() {
    let repo = unindexed();
    let path = repo.path();

    fails(
        &engine(&["daemon"]),
        1,
        "usage: aethyme-engine-cli daemon <serve|start|stop|status>",
    );
    fails(
        &engine(&["daemon", "status"]),
        1,
        "missing required option: --repo",
    );
    fails(
        &engine(&["daemon", "status", "--repo", "/nonexistent-aethyme"]),
        1,
        "--repo path is not a directory: /nonexistent-aethyme",
    );
    fails(
        &daemon("restart", &repo),
        1,
        "daemon: unknown action \"restart\"",
    );
    fails(
        &engine(&["daemon", "serve", "--repo", path, "--idle-timeout", "soon"]),
        1,
        "--idle-timeout: ",
    );
    // Without a graph store, serving stops with the store's error.
    let other = unindexed();
    fails(
        &engine(&[
            "daemon",
            "serve",
            "--repo",
            other.path(),
            "--idle-timeout",
            "1",
        ]),
        1,
        "graph",
    );
    assert!(!aethyme_engine::daemon::socket_path_for_identity(&other.root, &identity()).exists());
}

#[test]
fn stop_cleans_up_pidfiles_that_name_no_running_daemon() {
    let repo = unindexed();
    let pidfile = aethyme_engine::daemon::pidfile_path_for_identity(&repo.root, &identity());

    let idle = daemon("stop", &repo);
    ok(&idle);
    assert!(stderr(&idle).contains("engine daemon: not running"));

    std::fs::write(&pidfile, "not a pid\n").unwrap();
    let stale = daemon("stop", &repo);
    ok(&stale);
    assert!(
        stderr(&stale).contains("stale pidfile cleaned"),
        "{}",
        stderr(&stale)
    );
    assert!(!pidfile.exists());

    let mut exited = Command::new("true").spawn().unwrap();
    let pid = exited.id();
    exited.wait().unwrap();
    std::fs::write(&pidfile, pid.to_string()).unwrap();
    let gone = daemon("stop", &repo);
    ok(&gone);
    assert!(
        stderr(&gone).contains(&format!("pid {pid} already gone, pidfile cleaned")),
        "{}",
        stderr(&gone)
    );
    assert!(!pidfile.exists());

    // A process of another user cannot be signalled: the pidfile stays.
    let user = Command::new("id").arg("-u").output().unwrap();
    if stdout(&user).trim() != "0" {
        std::fs::write(&pidfile, "1").unwrap();
        fails(&daemon("stop", &repo), 1, "kill pid 1: ");
        assert!(pidfile.exists());
    }
}

#[test]
fn status_reports_what_answers_on_the_socket() {
    let repo = unindexed();
    let socket = aethyme_engine::daemon::socket_path_for_identity(&repo.root, &identity());

    fails(&daemon("status", &repo), 1, "engine daemon: not running (");

    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(&socket).unwrap();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut request = String::new();
        let mut reader = BufReader::new(stream);
        reader.read_line(&mut request).unwrap();
        reader.get_mut().write_all(b"{\"ok\":true}\n").unwrap();
        request
    });
    let answered = daemon("status", &repo);
    assert_eq!(ok(&answered), "engine daemon: {\"ok\":true}\n");
    assert_eq!(server.join().unwrap(), "{\"command\":\"ping\"}\n");

    // The listener is gone and its socket file is left behind.
    assert!(socket.exists());
    fails(&daemon("status", &repo), 1, "socket exists but ping failed");
    std::fs::remove_file(&socket).unwrap();
}

/// Stops the daemon when a test ends, however it ends.
struct StopOnDrop<'a>(&'a Fixture);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        let _ = daemon("stop", self.0);
    }
}

#[test]
fn start_spawns_one_daemon_and_stop_ends_it() {
    let repo = indexed();
    let pidfile = aethyme_engine::daemon::pidfile_path_for_identity(&repo.root, &identity());
    let _stop = StopOnDrop(&repo);
    let start = || {
        engine(&[
            "daemon",
            "start",
            "--repo",
            repo.path(),
            "--idle-timeout",
            "120",
        ])
    };

    let first = start();
    ok(&first);
    let pid = std::fs::read_to_string(&pidfile).unwrap();
    assert!(
        stderr(&first).contains(&format!("engine daemon spawned (pid {pid}, log ")),
        "{}",
        stderr(&first)
    );
    let second = start();
    ok(&second);
    assert!(
        stderr(&second).contains(&format!("engine daemon already running (pid {pid})")),
        "{}",
        stderr(&second)
    );

    let stopped = daemon("stop", &repo);
    ok(&stopped);
    assert!(
        stderr(&stopped).contains(&format!("SIGTERM sent to pid {pid}")),
        "{}",
        stderr(&stopped)
    );
    assert!(!pidfile.exists());
}
