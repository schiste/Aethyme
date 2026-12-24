//! A served daemon, driven over its socket, and the launcher that detaches one.
//!
//! The daemon runs in a child copy of this test binary so that it has its own
//! environment. [`Daemon`] kills and reaps it when the test ends, also on panic.

use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::process::{Child, ChildStderr};

use serde_json::{Value, json};

use super::*;
use crate::graph::navigation::callers_view_redb;
use crate::map::RepositoryMap;

const REPO_ENV: &str = "AETHYME_TEST_DAEMON_REPO";
const IDLE_ENV: &str = "AETHYME_TEST_DAEMON_IDLE_SECONDS";
const CHILD_TEST: &str = "daemon::server_tests::daemon_child_process";
const SOCKET_DIR_ENV: &str = "AETHYME_ENGINE_SOCKET_DIR";

/// Not a test of its own: the body of the daemon process.
#[test]
fn daemon_child_process() {
    let Some(repo) = std::env::var_os(REPO_ENV) else {
        return;
    };
    // Without an installed identity every process gets its own, and with it
    // its own socket name.
    crate::build_identity::install("test", "test");
    let mut config = DaemonConfig::new(PathBuf::from(repo));
    assert_eq!(config.idle_timeout.as_secs(), DEFAULT_IDLE_TIMEOUT_SECONDS);
    if let Ok(idle) = std::env::var(IDLE_ENV) {
        config = config.with_idle_timeout(Duration::from_secs(idle.parse().unwrap()));
    }
    match serve_forever(config) {
        Ok(()) => eprintln!("child: served"),
        Err(error) => eprintln!("child: failed: {error}"),
    }
}

fn identity() -> String {
    crate::build_identity::BuildIdentity {
        revision: "test".into(),
        commit: "test".into(),
    }
    .to_string()
}

struct Daemon {
    child: Child,
    stderr: BufReader<ChildStderr>,
    log: String,
    socket: PathBuf,
}

impl Daemon {
    fn spawn(repo: &Path, socket_dir: &Path, idle: Option<u64>) -> Self {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", CHILD_TEST, "--nocapture", "--test-threads=1"])
            .env(REPO_ENV, repo)
            .env(SOCKET_DIR_ENV, socket_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if let Some(idle) = idle {
            command.env(IDLE_ENV, idle.to_string());
        }
        let mut child = command.spawn().unwrap();
        let stderr = BufReader::new(child.stderr.take().unwrap());
        let socket = socket_path_in_dir(repo, socket_dir, &identity());
        Self {
            child,
            stderr,
            log: String::new(),
            socket,
        }
    }

    /// Read the daemon's log until `needle` appears. Ends at end of file when
    /// the process exits, so a daemon that never says it fails the test.
    fn wait_for(&mut self, needle: &str) -> String {
        loop {
            let mut line = String::new();
            let read = self.stderr.read_line(&mut line).unwrap();
            assert!(read > 0, "daemon ended without {needle:?}:\n{}", self.log);
            self.log.push_str(&line);
            // A daemon that was meant to fail would otherwise be waited on
            // for ever.
            let unexpected = needle.starts_with("child:") && line.contains("listening on");
            assert!(!unexpected, "daemon started:\n{}", self.log);
            if line.contains(needle) {
                return line;
            }
        }
    }

    fn ask(&self, request: Value) -> Value {
        serde_json::from_str(&send_request(&self.socket, &request).unwrap()).unwrap()
    }

    fn raw(&self, bytes: &[u8]) -> String {
        let mut stream = UnixStream::connect(&self.socket).unwrap();
        stream.write_all(bytes).unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    fn finish(&mut self) {
        self.wait_for("child: served");
        assert!(self.child.wait().unwrap().success());
        assert!(!self.socket.exists(), "the socket is removed on exit");
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn indexed_repo() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    fs::create_dir(&repo).unwrap();
    fs::write(
        repo.join("app.py"),
        "def answer():\n    return 42\n\n\ndef ask_question():\n    return answer()\n",
    )
    .unwrap();
    let (map, _) = RepositoryMap::build_from_fragments(&repo).unwrap();
    crate::index_store::materialize_graph_store(&repo, &map, "fixture").unwrap();
    (temp, repo)
}

#[test]
fn a_served_daemon_answers_each_command_and_stops_on_shutdown() {
    let (temp, repo) = indexed_repo();
    let mut daemon = Daemon::spawn(&repo, &temp.path().join("s"), None);
    daemon.wait_for("listening on");

    let store = GraphStore::open_read_only(&repo).unwrap();
    let ping = daemon.ask(json!({"command": "ping"}));
    assert_eq!(ping, daemon_ping_payload(&repo, &store).unwrap());
    assert_eq!(ping["backend"], "redb");
    assert_eq!(ping["files"], 1);
    assert_eq!(ping["functions"], 2);
    assert_eq!(ping["edges"], store.edge_count().unwrap());

    assert_eq!(
        daemon.ask(json!({"command": "identity"})),
        json!({
            "ok": true,
            "protocol_version": ENGINE_PROTOCOL_VERSION,
            "build_identity": identity(),
        })
    );

    let task = TaskInput::from_task_text("change answer");
    let expected = crate::json::task_localization_view(
        &task_anchors_view_redb(&store, &task).unwrap(),
        &task_scope_view_redb(&store, &task).unwrap(),
        &task_next_view_redb(&store, &task).unwrap(),
    );
    let localized = daemon.ask(json!({"command": "task-localize", "task": "change answer"}));
    assert_eq!(localized["ok"], true);
    assert_eq!(
        localized["result"],
        serde_json::from_str::<Value>(&expected).unwrap()
    );

    let batch = daemon.ask(json!({"command": "symbol-batch", "queries": ["answer", "zzqqxx"]}));
    assert_eq!(batch["result"]["answer"][0]["name"], "answer");
    assert_eq!(batch["result"]["answer"][0]["file"], "app.py");
    assert_eq!(batch["result"]["answer"][0]["line"], 1);
    assert_eq!(batch["result"]["zzqqxx"], json!([]));
    let none = daemon.ask(json!({"command": "symbol-batch", "queries": ["answer"], "limit": 0}));
    assert_eq!(none, json!({"ok": true, "result": {"answer": []}}));

    let id = batch["result"]["answer"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let callers = daemon.ask(json!({"command": "callers-of", "targets": [id, "fn:absent"]}));
    let expected: Vec<String> = callers_view_redb(&store, &id)
        .unwrap()
        .items
        .into_iter()
        .map(|item| item.display)
        .collect();
    assert!(!expected.is_empty());
    let displays: Vec<&str> = callers["result"][&id]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["display"].as_str().unwrap())
        .collect();
    assert_eq!(displays, expected);
    assert_eq!(callers["result"]["fn:absent"], json!([]));

    for (request, error) in [
        (
            json!({"command": "symbol-batch"}),
            "missing or empty `queries` array",
        ),
        (
            json!({"command": "symbol-batch", "queries": ["a"], "limit": -1}),
            "limit must be a non-negative integer",
        ),
        (
            json!({"command": "callers-of", "targets": [1]}),
            "targets[0] must be a string",
        ),
        (json!({"command": "nope"}), "unknown command: \"nope\""),
        (json!({}), "unknown command: \"\""),
    ] {
        assert_eq!(daemon.ask(request), json!({"ok": false, "error": error}));
    }

    assert!(
        daemon.raw(b"not json\n").contains("invalid JSON request: "),
        "a bad line is answered"
    );
    assert_eq!(daemon.raw(b""), "", "an empty connection gets no reply");
    assert!(
        daemon
            .raw(b"{\"command\":\"identity\"}\nsecond line")
            .contains("build_identity")
    );
    // No newline: the daemon stops reading past 64 KiB and answers.
    assert!(
        daemon
            .raw(&vec![b'x'; 64 * 1024 + 1])
            .contains("invalid JSON request: ")
    );

    drop(store);
    fs::remove_file(GraphStore::final_path(&repo)).unwrap();
    for request in [
        json!({"command": "ping"}),
        json!({"command": "task-localize", "task": "answer"}),
        json!({"command": "symbol-batch", "queries": ["answer"]}),
        json!({"command": "callers-of", "targets": ["answer"]}),
    ] {
        let reply = daemon.ask(request);
        assert_eq!(reply["ok"], false);
        assert!(reply["error"].as_str().unwrap().contains("is missing"));
    }

    assert_eq!(
        daemon.ask(json!({"command": "shutdown"})),
        json!({"ok": true})
    );
    daemon.wait_for("aethyme-engine-daemon: stopped");
    daemon.finish();
}

#[test]
fn a_stale_socket_is_replaced_and_a_live_one_is_respected() {
    let (temp, repo) = indexed_repo();
    let sockets = temp.path().join("s");
    fs::create_dir(&sockets).unwrap();
    let socket = socket_path_in_dir(&repo, &sockets, &identity());
    drop(UnixListener::bind(&socket).unwrap());
    assert!(socket.exists(), "a dropped listener leaves its file");

    let mut first = Daemon::spawn(&repo, &sockets, None);
    first.wait_for("listening on");
    let mut second = Daemon::spawn(&repo, &sockets, None);
    let refusal = second.wait_for("child: failed:");
    assert!(
        refusal.contains("engine daemon already running at"),
        "{refusal}"
    );
    assert!(second.child.wait().unwrap().success());

    assert_eq!(
        first.ask(json!({"command": "shutdown"})),
        json!({"ok": true})
    );
    first.finish();
}

#[test]
fn a_daemon_that_cannot_start_leaves_no_socket() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let sockets = temp.path().join("s");
    let failure = |sockets: &Path| {
        let mut daemon = Daemon::spawn(&repo, sockets, None);
        let line = daemon.wait_for("child: failed:");
        assert!(daemon.child.wait().unwrap().success());
        assert!(!daemon.socket.exists());
        line
    };
    assert!(failure(&sockets).contains("is missing"));

    let file = temp.path().join("not-a-directory");
    fs::write(&file, b"").unwrap();
    assert!(failure(&file).contains("create socket dir"));

    let (_indexed, repo) = indexed_repo();
    // Longer than any platform's limit for a socket address.
    let long = temp.path().join("s".repeat(120));
    let mut daemon = Daemon::spawn(&repo, &long, None);
    assert!(daemon.wait_for("child: failed:").contains("bind "));
}

/// The idle watcher wakes every 15 seconds, so this takes that long.
#[test]
fn an_idle_daemon_shuts_itself_down() {
    let (temp, repo) = indexed_repo();
    let mut daemon = Daemon::spawn(&repo, &temp.path().join("s"), Some(0));
    daemon.wait_for("listening on");
    daemon.wait_for("shutting down");
    daemon.finish();
}

#[test]
fn a_request_to_no_daemon_names_the_socket() {
    let temp = tempfile::tempdir().unwrap();
    let socket = temp.path().join("absent.sock");
    let error = send_request(&socket, &json!({"command": "ping"})).unwrap_err();
    assert!(
        error.starts_with(&format!("connect {}: ", socket.display())),
        "{error}"
    );
}

/// Kills and reaps a detached process when the test ends.
struct Detached(Child);

impl Drop for Detached {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn spawned(outcome: StartOutcome) -> Detached {
    match outcome {
        StartOutcome::Spawned(child) => Detached(child),
        StartOutcome::AlreadyRunning(pid) => panic!("already running as {pid}"),
    }
}

const REPORT: &str = "echo \"args:$*\"\necho \"stdin:${AETHYME_ENGINE_RUNTIME_PIN_STDIN-unset}\"\necho \"path:${AETHYME_ENGINE_RUNTIME_PIN_PATH-unset}\" >&2";

#[test]
fn starting_detaches_a_server_that_logs_and_is_recorded_in_the_pidfile() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path();
    let exe = repo.join("serve");
    script(&exe, REPORT);
    let options = StartOptions {
        idle_timeout: Some("7".into()),
    };
    let mut child = spawned(start_detached_with_runtime_pin(repo, &exe, &options, None).unwrap());
    assert_eq!(
        fs::read_to_string(pidfile_path_for(repo)).unwrap(),
        child.0.id().to_string()
    );
    assert!(child.0.wait().unwrap().success());
    let log = fs::read_to_string(logfile_path_for(repo)).unwrap();
    assert_eq!(
        log,
        format!(
            "args:daemon serve --repo {} --idle-timeout 7\nstdin:unset\npath:unset\n",
            repo.display()
        )
    );

    // It leads its own session, so closing the caller's terminal spares it.
    script(&exe, "exec sleep 60");
    let options = StartOptions::default();
    let child = spawned(start_detached_with_runtime_pin(repo, &exe, &options, None).unwrap());
    let pid = i32::try_from(child.0.id()).unwrap();
    // SAFETY: `getsid` takes a pid by value and dereferences nothing.
    assert_eq!(unsafe { libc::getsid(pid) }, pid);
}

#[test]
fn a_live_pidfile_prevents_a_second_server_and_a_stale_one_does_not() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path();
    let pidfile = pidfile_path_for(repo);
    fs::create_dir(repo.join(".aethyme")).unwrap();
    let options = StartOptions::default();

    let own = i32::try_from(std::process::id()).unwrap();
    fs::write(&pidfile, format!("{own}\n")).unwrap();
    let absent = repo.join("absent");
    let outcome = start_detached_with_runtime_pin(repo, &absent, &options, None).unwrap();
    assert!(matches!(outcome, StartOutcome::AlreadyRunning(pid) if pid == own));

    let exe = repo.join("serve");
    script(&exe, "exit 0");
    let mut gone = Command::new(&exe).spawn().unwrap();
    gone.wait().unwrap();
    for stale in [gone.id().to_string(), "not a pid".to_string()] {
        fs::write(&pidfile, &stale).unwrap();
        let child = spawned(start_detached_with_runtime_pin(repo, &exe, &options, None).unwrap());
        assert_eq!(
            fs::read_to_string(&pidfile).unwrap(),
            child.0.id().to_string()
        );
    }

    fs::write(&pidfile, "stale").unwrap();
    let error = start_detached_with_runtime_pin(repo, &absent, &options, None)
        .err()
        .unwrap();
    assert!(error.starts_with("spawn: "), "{error}");
    assert!(!pidfile.exists(), "a failed start records no server");
}

#[test]
fn a_server_that_cannot_be_recorded_is_stopped() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path();
    fs::create_dir(repo.join(".aethyme")).unwrap();
    // A dangling link: the pidfile looks absent, and writing it fails.
    std::os::unix::fs::symlink(repo.join("absent/pid"), pidfile_path_for(repo)).unwrap();
    let exe = repo.join("serve");
    script(&exe, "exec sleep 60");
    let error = start_detached_with_runtime_pin(repo, &exe, &StartOptions::default(), None)
        .err()
        .unwrap();
    assert!(error.starts_with("write pidfile: "), "{error}");
    let pid: i32 = error
        .rsplit_once("(stopped daemon ")
        .and_then(|(_, rest)| rest.trim_end_matches(')').parse().ok())
        .unwrap_or_else(|| panic!("{error}"));
    // SAFETY: signal 0 only checks that the process exists.
    let found = unsafe { libc::kill(pid, 0) };
    let reason = std::io::Error::last_os_error().raw_os_error();
    assert_eq!((found, reason), (-1, Some(libc::ESRCH)), "{pid} still runs");
}

#[test]
fn starting_reports_an_unusable_state_directory() {
    let options = StartOptions::default();
    let error = |repo: &Path| {
        start_detached_with_runtime_pin(repo, &repo.join("absent"), &options, None)
            .err()
            .unwrap()
    };
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join(".aethyme"), b"").unwrap();
    assert!(error(temp.path()).starts_with("create .aethyme: "));

    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(logfile_path_for(temp.path())).unwrap();
    assert!(error(temp.path()).starts_with("open logfile "));
}

#[test]
fn a_pinned_start_hands_the_pin_to_the_server_on_stdin() {
    let temp = tempfile::tempdir().unwrap();
    let repo = fs::canonicalize(temp.path()).unwrap();
    let managed = repo.join(".aethyme-managed");
    let name = "v1-fixture";
    let bundle = managed.join("versions").join(name);
    fs::create_dir_all(&bundle).unwrap();
    let engine = bundle.join("aethyme-engine-cli");
    // macOS gives `/dev/stdin` the device of its descriptor filesystem, so
    // `-ef` is false there for the same file; its `stat` with no operand reads
    // the descriptor itself.
    let same_file = if cfg!(target_os = "macos") {
        r#"[ "$(stat -f %d:%i)" = "$(stat -f %d:%i "$AETHYME_ENGINE_RUNTIME_PIN_PATH")" ]"#
    } else {
        r#"[ /dev/stdin -ef "$AETHYME_ENGINE_RUNTIME_PIN_PATH" ]"#
    };
    script(
        &engine,
        &format!(
            "echo \"$AETHYME_ENGINE_RUNTIME_PIN_STDIN $AETHYME_ENGINE_RUNTIME_PIN_PATH\"\n{same_file} && echo same"
        ),
    );
    let pin = RuntimeBundlePin::acquire_shared(&managed, name).unwrap();
    let pin_path = pin.pin_path().to_path_buf();
    let options = StartOptions::default();

    let other = repo.join("other");
    script(&other, "exit 0");
    for wrong in [other, repo.join("absent")] {
        let error = start_detached_with_runtime_pin(&repo, &wrong, &options, Some(&pin))
            .err()
            .unwrap();
        assert_eq!(
            error,
            "daemon executable does not match its runtime bundle pin"
        );
    }
    assert!(!pidfile_path_for(&repo).exists());

    let start =
        || spawned(start_detached_with_runtime_pin(&repo, &engine, &options, Some(&pin)).unwrap());
    // The server's stdin is the pin file itself.
    assert!(start().0.wait().unwrap().success());
    assert_eq!(
        fs::read_to_string(logfile_path_for(&repo)).unwrap(),
        format!("1 {}\nsame\n", pin_path.display())
    );

    script(&engine, "exec sleep 60");
    fs::remove_file(pidfile_path_for(&repo)).unwrap();
    let mut server = start();
    drop(pin);
    assert!(matches!(
        RuntimeBundlePin::try_acquire_exclusive(&managed, name).unwrap(),
        RuntimeBundlePinAttempt::Busy
    ));
    server.0.kill().unwrap();
    server.0.wait().unwrap();
    assert!(matches!(
        RuntimeBundlePin::try_acquire_exclusive(&managed, name).unwrap(),
        RuntimeBundlePinAttempt::Acquired(_)
    ));
}
