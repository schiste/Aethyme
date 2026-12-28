//! The hub in-process, against a scripted fake MCP server (POSIX sh).
//!
//! Each test runs its own hub in a private temporary directory with short
//! timings set through `HubConfig` (never the environment), and speaks the
//! hub protocol over its socket the way `connect` does. A hub waits a long
//! startup grace for its first attach, so a loaded runner cannot make it
//! exit before a test begins.

use std::io::{BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::hub::{
    FIRST_START_RETRY_BUDGET, HubConfig, HubPaths, UNHEALTHY_FILE, UNHEALTHY_FOR, UpstreamRecord,
    build_identity, process_start, reap_recorded_upstreams, serve, start_retry_sleeps,
    unhealthy_for, unhealthy_left, unhealthy_reason, write_record,
};
use super::jsonrpc::{self, read_message};
use super::mux::{INVALID_REQUEST, METHOD_NOT_FOUND};

/// A fake MCP server that behaves like real ones: it declares server
/// capabilities only. The hub always sends numeric ids and progress tokens,
/// so `sed` can pick them out. It logs every line it receives.
const FAKE_SERVER: &str = r#"#!/bin/sh
log="$FAKE_LOG"
printf 'started %s\n' "$$" >> "$log"
reply() { printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$1" "$2"; }
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$log"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  method=$(printf '%s' "$line" | sed -n 's/.*"method":"\([^"]*\)".*/\1/p')
  case "$method" in
    notifications/initialized)
      # A server that answers a notification, which has no id to answer.
      if [ -n "$FAKE_NOISY" ]; then
        printf '{"id":0,"error":{"code":-32601,"message":"Method not found"}}\n'
      fi
      ;;
    initialize)
      if [ -n "$FAKE_NOISY" ]; then
        printf 'Warning: failed to refresh token: oauth2: "invalid_grant" "Bad Request"\n'
      fi
      if [ -n "$FAKE_INIT_ERROR_VERSION" ] && printf '%s' "$line" | grep -q "\"protocolVersion\":\"$FAKE_INIT_ERROR_VERSION\""; then
        printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32000,"message":"no"}}\n' "$id"
        continue
      fi
      if [ -n "$FAKE_HANG_REINIT" ] && [ -e "$log.initialized" ]; then continue; fi
      touch "$log.initialized"
      if [ -z "$FAKE_HANG_INIT" ]; then
        reply "$id" '{"capabilities":{"resources":{"subscribe":true},"tools":{"listChanged":true}},"protocolVersion":"2025-06-18","serverInfo":{"name":"fake","version":"1"}}'
      fi
      ;;
    resources/subscribe|resources/unsubscribe) reply "$id" '{}' ;;
    tools/call)
      tool=$(printf '%s' "$line" | sed -n 's/.*"name":"\([^"]*\)".*/\1/p')
      case "$tool" in
        pid)
          if [ -n "$FAKE_NOISY" ]; then printf 'Warning: noise before a reply\n'; fi
          reply "$id" "{\"text\":\"$$\"}" ;;
        mode) reply "$id" "{\"text\":\"$FAKE_MODE\"}" ;;
        notify)
          printf '{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}\n'
          reply "$id" '{}' ;;
        progress)
          token=$(printf '%s' "$line" | sed -n 's/.*"progressToken":\([0-9][0-9]*\).*/\1/p')
          printf '{"jsonrpc":"2.0","method":"notifications/progress","params":{"progress":1,"progressToken":%s}}\n' "$token"
          reply "$id" '{}' ;;
        log)
          printf '{"jsonrpc":"2.0","method":"notifications/message","params":{"data":"private arguments","level":"info"}}\n'
          reply "$id" '{}' ;;
        touch)
          printf '{"jsonrpc":"2.0","method":"notifications/resources/updated","params":{"uri":"file:///a"}}\n'
          reply "$id" '{}' ;;
        roots)
          printf '{"jsonrpc":"2.0","id":900,"method":"roots/list","params":{}}\n'
          IFS= read -r answer
          printf 'answer %s\n' "$answer" >> "$log"
          reply "$id" '{}' ;;
        big)
          big=$(printf '%6000s' '' | tr ' ' x)
          reply "$id" "{\"text\":\"$big\"}" ;;
        slow) sleep 1; reply "$id" '{"late":true}' ;;
        crash) exit 3 ;;
      esac
      ;;
  esac
done
"#;

fn test_config(paths: HubPaths, events: PathBuf) -> HubConfig {
    HubConfig {
        paths,
        events_dir: Some(events),
        idle_timeout: Duration::from_millis(300),
        empty_grace: Duration::from_millis(300),
        startup_grace: Duration::from_secs(120),
        state_check_every: Duration::from_millis(100),
        accept_client_commands: true,
        peers: None,
        trusted: None,
        initial_backoff: Duration::from_millis(20),
        max_backoff: Duration::from_millis(80),
        init_timeout: Duration::from_secs(15),
        max_connections: 64,
        client_queue: 256,
        client_queue_bytes: 64 * 1024 * 1024,
        upstream_queue: 1024,
        upstream_queue_bytes: 64 * 1024 * 1024,
        per_client_in_flight: 64,
        global_in_flight: 1024,
        register_leases: false,
        handle_signals: false,
        http_port: None,
        max_protocol_upstreams: super::hub::DEFAULT_MAX_PROTOCOL_UPSTREAMS,
    }
}

struct TestHub {
    _dir: tempfile::TempDir,
    root: PathBuf,
    paths: HubPaths,
    script: PathBuf,
    thread: Option<thread::JoinHandle<std::io::Result<()>>>,
}

impl TestHub {
    fn start(adjust: impl FnOnce(&mut HubConfig)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let hub_dir = root.join("hub");
        std::fs::create_dir(&hub_dir).unwrap();
        std::fs::set_permissions(&hub_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let script = root.join("fake-server.sh");
        std::fs::write(&script, FAKE_SERVER).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let paths = HubPaths::new(&hub_dir);
        let mut config = test_config(paths.clone(), root.clone());
        adjust(&mut config);
        let thread = thread::spawn(move || serve(config));
        let deadline = Instant::now() + Duration::from_secs(10);
        while UnixStream::connect(&paths.socket).is_err() {
            assert!(Instant::now() < deadline, "the hub did not start");
            thread::sleep(Duration::from_millis(20));
        }
        Self {
            _dir: dir,
            root,
            paths,
            script,
            thread: Some(thread),
        }
    }

    fn log(&self, name: &str) -> PathBuf {
        self.root.join(format!("{name}.log"))
    }

    fn hello(&self, key: &str, log: &Path, extra: &[(&str, &str)]) -> Value {
        let mut env = vec![
            json!(["PATH", "/usr/bin:/bin"]),
            json!(["FAKE_LOG", log.to_string_lossy()]),
        ];
        env.extend(extra.iter().map(|(name, value)| json!([name, value])));
        json!({
            "hub": 1,
            "op": "attach",
            "build": build_identity(),
            "key": key,
            "name": "fake",
            "argv": [self.script.to_string_lossy()],
            "cwd": self.root,
            "env": env,
        })
    }

    fn status(&self) -> Value {
        let mut client = Client::connect(self);
        client.send(&json!({"hub": 1, "op": "status"}));
        client.recv().unwrap()
    }

    /// Wait for the hub to stop by itself.
    fn join(mut self, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        while self
            .thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
        {
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(50));
        }
        self.thread.take().map(|thread| thread.join()).is_some()
    }
}

impl Drop for TestHub {
    /// A hub that is still running when its test ends (a failed assertion
    /// included) is stopped: its directory goes, so it exits by itself.
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        let _removed = std::fs::remove_dir_all(&self.paths.directory);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !thread.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
    }
}

struct Client {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
}

impl Client {
    fn connect(hub: &TestHub) -> Self {
        let stream = UnixStream::connect(&hub.paths.socket).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        let reader = BufReader::new(stream.try_clone().unwrap());
        Self { stream, reader }
    }

    fn send(&mut self, message: &Value) {
        self.stream.write_all(&jsonrpc::encode(message)).unwrap();
    }

    fn recv(&mut self) -> Option<Value> {
        let line = read_message(&mut self.reader).ok()??;
        serde_json::from_slice(&line).ok()
    }

    /// Attach and initialize with these client capabilities; the hello reply
    /// and the initialize answer.
    fn attach_with(
        hub: &TestHub,
        key: &str,
        log: &Path,
        extra: &[(&str, &str)],
        protocol: &str,
        capabilities: Value,
    ) -> (Self, Value, Option<Value>) {
        let mut client = Self::connect(hub);
        client.send(&hub.hello(key, log, extra));
        let hello = client.recv().expect("hello reply");
        if hello["ok"] != true {
            return (client, hello, None);
        }
        client.send(&json!({
            "jsonrpc": "2.0", "id": "init", "method": "initialize",
            "params": {"protocolVersion": protocol, "capabilities": capabilities,
                       "clientInfo": {"name": "test", "version": "1"}}
        }));
        let initialized = client.recv();
        if initialized
            .as_ref()
            .is_some_and(|reply| reply.get("result").is_some())
        {
            client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        }
        (client, hello, initialized)
    }

    fn attach(
        hub: &TestHub,
        key: &str,
        log: &Path,
        extra: &[(&str, &str)],
        protocol: &str,
    ) -> (Self, Value, Option<Value>) {
        Self::attach_with(hub, key, log, extra, protocol, json!({}))
    }

    fn call(&mut self, id: Value, tool: &str) {
        self.send(&json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": tool, "arguments": {}}
        }));
    }

    fn request(&mut self, id: Value, method: &str, params: Value) {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
    }
}

/// A distinct 64-character hex key per test letter.
fn key(letter: char) -> String {
    format!("{:02x}", u32::from(letter)).repeat(32)
}

fn read_log(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn wait_for(condition: impl Fn() -> bool, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    while !condition() {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(50));
    }
    true
}

const PROTOCOL: &str = "2025-06-18";

#[test]
fn two_clients_share_one_upstream_initialized_by_the_hub_itself() {
    let hub = TestHub::start(|_| {});
    let log = hub.log("shared");
    // The first client declares capabilities; the upstream never sees them.
    let (mut first, hello, initialized) = Client::attach_with(
        &hub,
        &key('a'),
        &log,
        &[],
        PROTOCOL,
        json!({"roots": {"listChanged": true}, "sampling": {}}),
    );
    assert_eq!(hello["ok"], true, "{hello}");
    let initialized = initialized.unwrap();
    assert_eq!(initialized["id"], "init");
    assert_eq!(initialized["result"]["protocolVersion"], PROTOCOL);
    let (mut second, _, initialized) = Client::attach(&hub, &key('a'), &log, &[], PROTOCOL);
    assert_eq!(initialized.unwrap()["id"], "init");

    first.call(json!(1), "pid");
    second.call(json!(1), "pid");
    let one = first.recv().unwrap();
    let two = second.recv().unwrap();
    assert_eq!(one["id"], 1);
    assert_eq!(two["id"], 1);
    assert_eq!(one["result"]["text"], two["result"]["text"]);
    second.call(json!("1"), "pid");
    assert_eq!(second.recv().unwrap()["id"], "1");

    let log_text = read_log(&log);
    assert_eq!(log_text.matches("started ").count(), 1, "{log_text}");
    let initialize_line = log_text
        .lines()
        .find(|line| line.contains("\"method\":\"initialize\""))
        .unwrap();
    assert!(
        initialize_line.contains("\"capabilities\":{}"),
        "{initialize_line}"
    );
    assert!(
        initialize_line.contains("aethyme-mcp-hub"),
        "{initialize_line}"
    );
    assert!(!initialize_line.contains("roots"), "{initialize_line}");
    assert_eq!(log_text.matches("notifications/initialized").count(), 1);

    let report = hub.status();
    assert_eq!(report["upstreams"][0]["clients"], 2);
    assert_eq!(
        report["upstreams"][0]["pid"].to_string(),
        one["result"]["text"].as_str().unwrap()
    );
    assert_eq!(report["counters"][&key('a')[..12]]["requests"], 3);
    drop((first, second));
    assert!(
        hub.join(Duration::from_secs(10)),
        "the idle hub did not stop"
    );
}

#[test]
fn server_requests_are_refused_and_never_reach_a_client() {
    let hub = TestHub::start(|_| {});
    let log = hub.log("roots");
    let (mut client, _, _) = Client::attach_with(
        &hub,
        &key('b'),
        &log,
        &[],
        PROTOCOL,
        json!({"roots": {"listChanged": true}}),
    );
    // A client's roots notification is swallowed.
    client.send(&json!({"jsonrpc": "2.0", "method": "notifications/roots/list_changed"}));
    client.call(json!(1), "roots");
    let reply = client.recv().unwrap();
    assert_eq!(
        reply["id"], 1,
        "the client must not see the server request: {reply}"
    );
    let log_text = read_log(&log);
    let answer = log_text
        .lines()
        .find(|line| line.starts_with("answer "))
        .unwrap();
    assert!(
        answer.contains(&format!("\"code\":{METHOD_NOT_FOUND}")),
        "{answer}"
    );
    assert!(!log_text.contains("roots/list_changed"), "{log_text}");
    assert_eq!(
        hub.status()["counters"][&key('b')[..12]]["refused_server_requests"],
        1
    );
}

#[test]
fn progress_maps_back_and_list_changed_fans_out() {
    let hub = TestHub::start(|_| {});
    let log = hub.log("fanout");
    let (mut first, _, _) = Client::attach(&hub, &key('c'), &log, &[], PROTOCOL);
    let (mut second, _, _) = Client::attach(&hub, &key('c'), &log, &[], PROTOCOL);
    first.send(&json!({
        "jsonrpc": "2.0", "id": "p1", "method": "tools/call",
        "params": {"name": "progress", "arguments": {}, "_meta": {"progressToken": "tok"}}
    }));
    let progress = first.recv().unwrap();
    assert_eq!(progress["method"], "notifications/progress");
    assert_eq!(progress["params"]["progressToken"], "tok");
    assert_eq!(first.recv().unwrap()["id"], "p1");

    second.call(json!(7), "notify");
    assert_eq!(
        second.recv().unwrap()["method"],
        "notifications/tools/list_changed"
    );
    assert_eq!(second.recv().unwrap()["id"], 7);
    assert_eq!(
        first.recv().unwrap()["method"],
        "notifications/tools/list_changed"
    );
}

#[test]
fn logging_and_subscriptions_stay_per_client() {
    let hub = TestHub::start(|config| config.idle_timeout = Duration::from_secs(10));
    let log = hub.log("session");
    let (mut first, _, _) = Client::attach(&hub, &key('d'), &log, &[], PROTOCOL);
    let (mut second, _, _) = Client::attach(&hub, &key('d'), &log, &[], PROTOCOL);
    let (mut third, _, _) = Client::attach(&hub, &key('d'), &log, &[], PROTOCOL);

    first.request(json!(1), "logging/setLevel", json!({"level": "debug"}));
    assert_eq!(
        first.recv().unwrap(),
        json!({"jsonrpc": "2.0", "id": 1, "result": {}})
    );
    first.call(json!(2), "log");
    // The log line is dropped; only the reply arrives.
    assert_eq!(first.recv().unwrap()["id"], 2);

    let subscribe = json!({"uri": "file:///a"});
    first.request(json!(3), "resources/subscribe", subscribe.clone());
    assert_eq!(first.recv().unwrap()["id"], 3);
    second.request(json!(3), "resources/subscribe", subscribe.clone());
    assert_eq!(second.recv().unwrap()["id"], 3);
    third.call(json!(4), "touch");
    assert_eq!(
        third.recv().unwrap()["id"],
        4,
        "not subscribed: only its reply"
    );
    for client in [&mut first, &mut second] {
        let updated = client.recv().unwrap();
        assert_eq!(updated["method"], "notifications/resources/updated");
        assert_eq!(updated["params"]["uri"], "file:///a");
    }
    first.request(json!(5), "resources/unsubscribe", subscribe.clone());
    assert_eq!(first.recv().unwrap()["id"], 5);
    let log_text = read_log(&log);
    assert!(!log_text.contains("logging/setLevel"), "{log_text}");
    assert_eq!(
        log_text.matches("resources/subscribe").count(),
        1,
        "{log_text}"
    );
    assert_eq!(log_text.matches("resources/unsubscribe").count(), 0);
    // The last subscriber leaves by disconnecting: the upstream is unsubscribed.
    drop(second);
    assert!(wait_for(
        || read_log(&log).matches("resources/unsubscribe").count() == 1,
        Duration::from_secs(10)
    ));
    assert_eq!(
        hub.status()["counters"][&key('d')[..12]]["dropped_log_messages"],
        1
    );
}

#[test]
fn a_disconnect_mid_request_cancels_upstream_and_drops_the_late_reply() {
    let hub = TestHub::start(|config| config.idle_timeout = Duration::from_secs(5));
    let log = hub.log("cancel");
    let (mut leaving, _, _) = Client::attach(&hub, &key('e'), &log, &[], PROTOCOL);
    let (mut staying, _, _) = Client::attach(&hub, &key('e'), &log, &[], PROTOCOL);
    leaving.call(json!(9), "slow");
    thread::sleep(Duration::from_millis(200));
    leaving.stream.shutdown(std::net::Shutdown::Both).unwrap();
    drop(leaving);
    assert!(
        wait_for(
            || read_log(&log).contains("notifications/cancelled"),
            Duration::from_secs(10)
        ),
        "{}",
        read_log(&log)
    );
    staying.call(json!(1), "pid");
    let reply = staying.recv().unwrap();
    assert_eq!(reply["id"], 1);
    assert!(reply["result"].get("late").is_none());
}

#[test]
fn a_crash_fails_requests_retryably_restarts_and_turns_unhealthy() {
    let hub = TestHub::start(|config| {
        config.idle_timeout = Duration::from_secs(5);
        config.empty_grace = Duration::from_secs(5);
    });
    let log = hub.log("crash");
    let (mut client, _, _) = Client::attach(&hub, &key('f'), &log, &[], PROTOCOL);
    for round in 0..4 {
        client.call(json!(round), "crash");
        let error = client.recv().unwrap();
        assert_eq!(error["id"], round, "{error}");
        assert_eq!(error["error"]["code"], jsonrpc::RETRYABLE);
        assert_eq!(error["error"]["data"]["retryable"], true);
        let changed = client.recv().unwrap();
        assert_eq!(changed["method"], "notifications/tools/list_changed");
    }
    assert_eq!(read_log(&log).matches("started ").count(), 5);
    client.call(json!(4), "crash");
    let mut closed = false;
    for _ in 0..3 {
        match client.recv() {
            None => {
                closed = true;
                break;
            }
            Some(message) => assert!(message.get("error").is_some(), "{message}"),
        }
    }
    assert!(closed);
    let (_, hello, _) = Client::attach(&hub, &key('f'), &log, &[], PROTOCOL);
    assert_eq!(hello["ok"], false);
    assert_eq!(hello["reason"], "unhealthy");
}

#[test]
fn requests_during_a_restart_are_held_until_the_upstream_is_ready() {
    let hub = TestHub::start(|config| {
        config.idle_timeout = Duration::from_secs(5);
        config.initial_backoff = Duration::from_millis(500);
        config.max_backoff = Duration::from_millis(500);
    });
    let log = hub.log("held");
    let (mut client, _, _) = Client::attach(&hub, &key('g'), &log, &[], PROTOCOL);
    client.call(json!(1), "pid");
    let before = client.recv().unwrap()["result"]["text"].clone();
    client.call(json!(2), "crash");
    assert_eq!(client.recv().unwrap()["error"]["code"], jsonrpc::RETRYABLE);
    // Sent while the upstream is down: held, then answered by the new one.
    client.call(json!(3), "pid");
    let changed = client.recv().unwrap();
    assert_eq!(changed["method"], "notifications/tools/list_changed");
    let after = client.recv().unwrap();
    assert_eq!(after["id"], 3, "{after}");
    assert_ne!(after["result"]["text"], before);
    // The held request reached the new process after its initialize.
    let log_text = read_log(&log);
    let restarted = log_text.rfind("started ").unwrap();
    let tail = &log_text[restarted..];
    let initialized = tail.find("notifications/initialized").unwrap();
    let call = tail.find("tools/call").unwrap();
    assert!(initialized < call, "{tail}");
}

#[test]
fn an_initialize_that_never_answers_marks_the_key_unhealthy() {
    let hub = TestHub::start(|config| {
        config.init_timeout = Duration::from_millis(500);
        config.idle_timeout = Duration::from_secs(5);
        // The hub must outlive the refusal for the second attach.
        config.empty_grace = Duration::from_secs(60);
    });
    let log = hub.log("hang");
    let (_, hello, answer) =
        Client::attach(&hub, &key('h'), &log, &[("FAKE_HANG_INIT", "1")], PROTOCOL);
    assert_eq!(hello["ok"], true);
    assert_eq!(
        answer.unwrap(),
        json!({"aethyme_hub": "fallback", "reason": "initialize_timeout"})
    );
    let (_, hello, _) = Client::attach(&hub, &key('h'), &log, &[], PROTOCOL);
    assert_eq!(hello["ok"], false);
    assert_eq!(hello["reason"], "unhealthy");
    // Persisted for the next hub and for `connect`.
    assert_eq!(
        unhealthy_reason(&hub.paths.directory, &key('h')).as_deref(),
        Some("initialize_timeout")
    );
    // One slow start must not turn every client away for ten minutes.
    let marks = std::fs::read(hub.paths.directory.join(UNHEALTHY_FILE)).unwrap();
    let marks: Value = serde_json::from_slice(&marks).unwrap();
    let until = marks[key('h')]["until_ms"].as_u64().unwrap();
    assert!(until <= super::telemetry::now_ms() + 30_000);
    assert_eq!(unhealthy_for("crashes"), UNHEALTHY_FOR);
}

#[test]
fn an_idle_upstream_stops_and_then_the_hub_exits() {
    let hub = TestHub::start(|_| {});
    let log = hub.log("idle");
    let (mut client, _, _) = Client::attach(&hub, &key('i'), &log, &[], PROTOCOL);
    client.call(json!(1), "pid");
    let pid: i32 = client.recv().unwrap()["result"]["text"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    drop(client);
    assert!(hub.join(Duration::from_secs(10)), "the hub did not exit");
    let gone = wait_for(
        || {
            // SAFETY: signal 0 only checks whether `pid` exists; no signal is sent.
            unsafe { libc::kill(pid, 0) != 0 }
        },
        Duration::from_secs(10),
    );
    assert!(gone, "the upstream {pid} outlived its hub");
}

#[test]
fn a_hub_whose_state_directory_is_removed_exits_and_stops_its_upstreams() {
    let hub = TestHub::start(|config| config.empty_grace = Duration::from_secs(3600));
    let log = hub.log("lost");
    let (mut client, _, _) = Client::attach(&hub, &key('l'), &log, &[], PROTOCOL);
    client.call(json!(1), "pid");
    let pid: i32 = client.recv().unwrap()["result"]["text"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    // With a client attached and a one-hour grace nothing else ends it.
    std::fs::remove_dir_all(&hub.paths.directory).unwrap();
    let started = Instant::now();
    assert!(
        hub.join(Duration::from_secs(10)),
        "the hub outlived its state directory"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?} at a 100 ms check interval",
        started.elapsed()
    );
    let gone = wait_for(
        // SAFETY: signal 0 only checks whether `pid` exists; no signal is sent.
        || unsafe { libc::kill(pid, 0) != 0 },
        Duration::from_secs(10),
    );
    assert!(gone, "the upstream {pid} outlived its hub");
}

#[test]
fn a_hub_outside_the_sandbox_never_runs_a_command_a_client_sends() {
    let hub = TestHub::start(|config| config.accept_client_commands = false);
    let log = hub.log("refused");
    let (_client, hello, initialized) = Client::attach(&hub, &key('r'), &log, &[], PROTOCOL);
    assert_eq!(hello["ok"], false, "{hello}");
    assert_eq!(hello["reason"], "client_commands_refused");
    assert!(initialized.is_none());
    assert!(
        !log.exists(),
        "the client's command must not have been started"
    );
}

#[test]
fn a_hub_whose_socket_was_replaced_exits() {
    let hub = TestHub::start(|config| config.empty_grace = Duration::from_secs(3600));
    std::fs::remove_file(&hub.paths.socket).unwrap();
    std::fs::write(&hub.paths.socket, b"not a socket").unwrap();
    assert!(
        hub.join(Duration::from_secs(10)),
        "the hub kept running without its socket"
    );
}

#[test]
fn different_keys_and_env_files_get_separate_upstreams_with_their_own_env() {
    let hub = TestHub::start(|_| {});
    let prod_log = hub.log("prod");
    let staging_log = hub.log("staging");
    let (mut prod, _, _) = Client::attach(
        &hub,
        &key('1'),
        &prod_log,
        &[("FAKE_MODE", "prod")],
        PROTOCOL,
    );
    let (mut staging, _, _) = Client::attach(
        &hub,
        &key('2'),
        &staging_log,
        &[("FAKE_MODE", "staging")],
        PROTOCOL,
    );
    prod.call(json!(1), "mode");
    staging.call(json!(1), "mode");
    assert_eq!(prod.recv().unwrap()["result"]["text"], "prod");
    assert_eq!(staging.recv().unwrap()["result"]["text"], "staging");
    prod.call(json!(2), "pid");
    staging.call(json!(2), "pid");
    assert_ne!(
        prod.recv().unwrap()["result"]["text"],
        staging.recv().unwrap()["result"]["text"]
    );
}

#[test]
fn another_spec_means_a_private_server() {
    let hub = TestHub::start(|config| config.idle_timeout = Duration::from_secs(5));
    let log = hub.log("protocol");
    let (_first, _, _) = Client::attach(&hub, &key('3'), &log, &[], PROTOCOL);
    // Same key, different argv/cwd/env: refused before anything starts.
    let (_, hello, _) = Client::attach(&hub, &key('3'), &log, &[("EXTRA", "1")], PROTOCOL);
    assert_eq!(hello["ok"], false);
    assert_eq!(hello["reason"], "spec_mismatch");
}

const OLDER_PROTOCOL: &str = "2024-11-05";

fn pid_of(client: &mut Client, id: u64) -> String {
    client.call(json!(id), "pid");
    let reply = client.recv().unwrap();
    assert_eq!(reply["id"], id, "{reply}");
    reply["result"]["text"].as_str().unwrap().to_string()
}

#[test]
fn clients_on_different_protocol_versions_each_get_a_shared_upstream() {
    let hub = TestHub::start(|config| config.idle_timeout = Duration::from_secs(5));
    let log = hub.log("split");
    let (mut first, _, answer) = Client::attach(&hub, &key('3'), &log, &[], PROTOCOL);
    assert!(answer.unwrap().get("result").is_some());
    let (mut older, hello, answer) = Client::attach(&hub, &key('3'), &log, &[], OLDER_PROTOCOL);
    assert_eq!(hello["ok"], true);
    let answer = answer.unwrap();
    assert!(answer.get("result").is_some(), "refused: {answer}");
    let (mut older_too, _, answer) = Client::attach(&hub, &key('3'), &log, &[], OLDER_PROTOCOL);
    assert!(answer.unwrap().get("result").is_some());

    let current_pid = pid_of(&mut first, 1);
    let older_pid = pid_of(&mut older, 2);
    // Same version: one process, however many clients.
    assert_eq!(pid_of(&mut older_too, 3), older_pid);
    // Another version: its own process.
    assert_ne!(current_pid, older_pid);
    let log_text = read_log(&log);
    assert_eq!(log_text.matches("started ").count(), 2, "{log_text}");

    let report = hub.status();
    let upstreams = report["upstreams"].as_array().unwrap();
    assert_eq!(upstreams.len(), 2, "{report}");
    let mut clients: Vec<u64> = upstreams
        .iter()
        .map(|upstream| upstream["clients"].as_u64().unwrap())
        .collect();
    clients.sort_unstable();
    assert_eq!(clients, [1, 2]);
    let events = read_log(&hub.root.join(super::telemetry::EVENTS_FILE));
    assert_eq!(events.matches("protocol_split").count(), 1, "{events}");
    assert!(events.contains("protocol_version=2024-11-05"), "{events}");

    drop((first, older, older_too));
    assert!(
        hub.join(Duration::from_secs(10)),
        "the idle hub did not stop"
    );
}

/// The pids a fake server logged as started, in order.
fn started_pids(log: &Path) -> Vec<i32> {
    read_log(log)
        .lines()
        .filter_map(|line| line.strip_prefix("started ")?.trim().parse().ok())
        .collect()
}

fn process_alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

#[test]
fn a_sibling_whose_initialize_fails_is_reaped_and_does_not_keep_the_hub_alive() {
    let hub = TestHub::start(|_| {});
    let log = hub.log("sibling-error");
    let extra = [("FAKE_INIT_ERROR_VERSION", OLDER_PROTOCOL)];
    let (first, _, answer) = Client::attach(&hub, &key('3'), &log, &extra, PROTOCOL);
    assert!(answer.unwrap().get("result").is_some());
    let (failed, hello, answer) = Client::attach(&hub, &key('3'), &log, &extra, OLDER_PROTOCOL);
    assert_eq!(hello["ok"], true);
    let answer = answer.unwrap();
    assert_eq!(answer["aethyme_hub"], "fallback", "{answer}");
    assert!(
        answer["reason"]
            .as_str()
            .unwrap()
            .starts_with("upstream_initialize_error"),
        "{answer}"
    );
    let pids = started_pids(&log);
    assert_eq!(pids.len(), 2, "{pids:?}");
    // The sibling's process is stopped and its cap slot freed.
    assert!(
        wait_for(|| !process_alive(pids[1]), Duration::from_secs(10)),
        "the sibling's process is still running"
    );
    assert_eq!(hub.status()["upstreams"].as_array().unwrap().len(), 1);
    // Marked unhealthy: the next client of that version falls back at once.
    let (_other, _, answer) = Client::attach(&hub, &key('3'), &log, &extra, OLDER_PROTOCOL);
    assert_eq!(
        answer.unwrap(),
        json!({"aethyme_hub": "fallback", "reason": "unhealthy"})
    );
    drop((first, failed));
    assert!(
        hub.join(Duration::from_secs(10)),
        "the idle hub did not stop"
    );
}

#[test]
fn a_protocol_version_that_is_not_a_version_gets_no_upstream() {
    let hub = TestHub::start(|config| config.idle_timeout = Duration::from_secs(5));
    let log = hub.log("invalid-version");
    let (first, _, _) = Client::attach(&hub, &key('3'), &log, &[], PROTOCOL);
    for bad in ["has space", "semi;colon", &"9".repeat(33), ""] {
        let (_, hello, answer) = Client::attach(&hub, &key('3'), &log, &[], bad);
        assert_eq!(hello["ok"], true);
        assert_eq!(
            answer.unwrap(),
            json!({"aethyme_hub": "fallback", "reason": "protocol_version"}),
            "{bad:?}"
        );
    }
    assert_eq!(started_pids(&log).len(), 1);
    assert_eq!(hub.status()["upstreams"].as_array().unwrap().len(), 1);
    let events = read_log(&hub.root.join(super::telemetry::EVENTS_FILE));
    assert!(!events.contains("protocol_split"), "{events}");
    drop(first);
}

#[test]
fn an_absent_protocol_version_and_the_word_none_are_different_upstreams() {
    let hub = TestHub::start(|config| config.idle_timeout = Duration::from_secs(5));
    let log = hub.log("absent");
    let (mut first, _, _) = Client::attach(&hub, &key('3'), &log, &[], PROTOCOL);
    let (mut named, _, answer) = Client::attach(&hub, &key('3'), &log, &[], "none");
    assert!(answer.unwrap().get("result").is_some());
    // An initialize with no protocolVersion at all.
    let mut absent = Client::connect(&hub);
    absent.send(&hub.hello(&key('3'), &log, &[]));
    assert_eq!(absent.recv().unwrap()["ok"], true);
    absent.send(&json!({
        "jsonrpc": "2.0", "id": "init", "method": "initialize",
        "params": {"capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}
    }));
    assert!(absent.recv().unwrap().get("result").is_some());
    let pids = [
        pid_of(&mut first, 1),
        pid_of(&mut named, 2),
        pid_of(&mut absent, 3),
    ];
    assert_eq!(
        pids.iter().collect::<std::collections::BTreeSet<_>>().len(),
        3,
        "{pids:?}"
    );
}

#[test]
fn one_failed_spawn_is_retried_instead_of_marking_the_server_unhealthy() {
    let hub = TestHub::start(|config| config.idle_timeout = Duration::from_secs(5));
    let log = hub.log("spawn-retry");
    let mut hello = hub.hello(&key('4'), &log, &[]);
    // The server does not exist yet: the first spawn fails, as it does when
    // the OS refuses one for a moment.
    let late = hub.root.join("late-server.sh");
    hello["argv"] = json!([late.to_string_lossy()]);
    let script = hub.script.clone();
    let installer = thread::spawn({
        let late = late.clone();
        move || {
            thread::sleep(Duration::from_millis(30));
            std::fs::copy(&script, &late).unwrap();
        }
    });
    let mut client = Client::connect(&hub);
    client.send(&hello);
    assert_eq!(client.recv().unwrap()["ok"], true);
    client.send(&json!({
        "jsonrpc": "2.0", "id": "init", "method": "initialize",
        "params": {"protocolVersion": PROTOCOL, "capabilities": {},
                   "clientInfo": {"name": "test", "version": "1"}}
    }));
    let answer = client.recv().unwrap();
    installer.join().unwrap();
    assert!(answer.get("result").is_some(), "{answer}");
    let report = hub.status();
    assert!(
        report["counters"][&key('4')[..12]]["start_retries"]
            .as_u64()
            .unwrap()
            >= 1,
        "{report}"
    );
    assert!(
        report["unhealthy"].as_object().unwrap().is_empty(),
        "{report}"
    );
    let events = read_log(&hub.root.join(super::telemetry::EVENTS_FILE));
    assert!(events.contains("upstream_start_retry"), "{events}");
    drop(client);
}

#[test]
fn a_start_that_keeps_failing_still_ends_unhealthy() {
    let hub = TestHub::start(|_| {});
    let log = hub.log("spawn-fails");
    let mut hello = hub.hello(&key('5'), &log, &[]);
    hello["argv"] = json!([hub.root.join("never-there.sh").to_string_lossy()]);
    let mut client = Client::connect(&hub);
    client.send(&hello);
    let reply = client.recv().unwrap();
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        reply["reason"]
            .as_str()
            .unwrap()
            .starts_with("upstream_spawn_failed"),
        "{reply}"
    );
    assert!(hub.status()["unhealthy"][&key('5')[..12]].is_object());
}

#[test]
fn first_start_retries_end_inside_the_clients_attach_budget() {
    // Production backoff. The first-start path runs before the hello reply,
    // and the client gives up after ATTACH_BUDGET.
    let config = HubConfig::production(Path::new("/unused"));
    let first = start_retry_sleeps(
        config.initial_backoff,
        config.max_backoff,
        Some(FIRST_START_RETRY_BUDGET),
    );
    assert!(!first.is_empty(), "a first start still retries once");
    assert!(
        first.iter().sum::<Duration>() < super::hub_client::ATTACH_BUDGET,
        "{first:?}"
    );
    // A restart has no waiting client and keeps the full ladder.
    let restart = start_retry_sleeps(config.initial_backoff, config.max_backoff, None);
    assert_eq!(restart.len(), 3);
    // Without the budget the ladder would outlast the client, so the budget
    // is what keeps the first start inside it.
    assert!(restart.iter().sum::<Duration>() >= super::hub_client::ATTACH_BUDGET);
}

#[test]
fn a_lease_request_id_differs_for_every_spawned_process() {
    let first = super::hub::lease_request_name(10, "abcdef012345", 1, 500);
    let retry = super::hub::lease_request_name(10, "abcdef012345", 1, 501);
    assert_ne!(first, retry);
    assert_eq!(
        first,
        super::hub::lease_request_name(10, "abcdef012345", 1, 500)
    );
}

#[test]
fn a_server_past_its_protocol_upstream_cap_falls_back_to_a_private_server() {
    let hub = TestHub::start(|config| {
        config.idle_timeout = Duration::from_secs(5);
        config.max_protocol_upstreams = 2;
    });
    let log = hub.log("cap");
    let (first, _, _) = Client::attach(&hub, &key('3'), &log, &[], PROTOCOL);
    let (second, _, answer) = Client::attach(&hub, &key('3'), &log, &[], OLDER_PROTOCOL);
    assert!(answer.unwrap().get("result").is_some());
    let (third, hello, answer) = Client::attach(&hub, &key('3'), &log, &[], "2024-10-07");
    assert_eq!(hello["ok"], true);
    assert_eq!(
        answer.unwrap(),
        json!({"aethyme_hub": "fallback", "reason": "protocol_version"})
    );
    let report = hub.status();
    assert_eq!(report["upstreams"].as_array().unwrap().len(), 2, "{report}");
    let log_text = read_log(&log);
    assert_eq!(log_text.matches("started ").count(), 2, "{log_text}");
    drop((first, second, third));
    assert!(
        hub.join(Duration::from_secs(10)),
        "the idle hub did not stop"
    );
}

#[test]
fn batches_reused_ids_and_too_many_requests_get_errors_not_silence() {
    let hub = TestHub::start(|config| {
        config.idle_timeout = Duration::from_secs(5);
        config.per_client_in_flight = 1;
    });
    let log = hub.log("errors");
    let (mut client, _, _) = Client::attach(&hub, &key('4'), &log, &[], PROTOCOL);
    client.send(&json!([{"jsonrpc": "2.0", "id": 1, "method": "tools/list"}]));
    let batch = client.recv().unwrap();
    assert_eq!(batch["error"]["code"], INVALID_REQUEST);
    client.call(json!(2), "slow");
    // Same id again while in flight, and over the per-client cap.
    client.call(json!(2), "pid");
    let error = client.recv().unwrap();
    assert_eq!(error["id"], 2);
    assert!(error.get("error").is_some(), "{error}");
    client.call(json!(3), "pid");
    let busy = client.recv().unwrap();
    assert_eq!(busy["id"], 3);
    assert_eq!(busy["error"]["code"], jsonrpc::RETRYABLE);
    assert_eq!(client.recv().unwrap()["result"]["late"], true);
}

#[test]
fn a_client_over_its_byte_bound_is_disconnected_and_others_keep_working() {
    let hub = TestHub::start(|config| {
        config.idle_timeout = Duration::from_secs(5);
        config.client_queue_bytes = 3000;
    });
    let log = hub.log("overflow");
    let (mut greedy, _, _) = Client::attach(&hub, &key('5'), &log, &[], PROTOCOL);
    let (mut other, _, _) = Client::attach(&hub, &key('5'), &log, &[], PROTOCOL);
    greedy.call(json!(1), "big");
    assert!(
        greedy.recv().is_none(),
        "over 3000 queued bytes: disconnected"
    );
    other.call(json!(1), "pid");
    assert_eq!(other.recv().unwrap()["id"], 1);
    assert!(hub.status()["counters"][&key('5')[..12]]["queue_overflows"] == 1);
}

#[test]
fn connections_are_capped_and_another_build_is_refused() {
    let hub = TestHub::start(|config| config.max_connections = 2);
    let log = hub.log("cap");
    // Attach until refused: never more than the cap, and the refusal says why
    // (a lingering start-up probe may take a slot, so count what got in).
    let mut accepted = Vec::new();
    let mut refusal = None;
    for _ in 0..4 {
        let mut client = Client::connect(&hub);
        client.send(&hub.hello(&key('6'), &log, &[]));
        let reply = client.recv().unwrap();
        if reply["ok"] == true {
            client.send(&json!({
                "jsonrpc": "2.0", "id": "init", "method": "initialize",
                "params": {"protocolVersion": PROTOCOL, "capabilities": {},
                           "clientInfo": {"name": "test", "version": "1"}}
            }));
            assert!(client.recv().is_some());
            accepted.push(client);
        } else {
            refusal = Some(reply);
            break;
        }
    }
    assert!(
        !accepted.is_empty() && accepted.len() <= 2,
        "{}",
        accepted.len()
    );
    assert_eq!(refusal.unwrap()["reason"], "too_many_connections");

    let other = TestHub::start(|_| {});
    let mut client = Client::connect(&other);
    let mut hello = other.hello(&key('7'), &log, &[]);
    hello["build"] = json!("another build");
    client.send(&hello);
    let reply = client.recv().unwrap();
    assert_eq!(reply["ok"], false);
    assert_eq!(reply["reason"], "build_mismatch");
}

#[test]
fn events_are_recorded_without_bodies() {
    let hub = TestHub::start(|_| {});
    let log = hub.log("events");
    let (mut client, _, _) = Client::attach(&hub, &key('8'), &log, &[], PROTOCOL);
    client.call(json!("secret-request-id"), "pid");
    client.recv().unwrap();
    let events = read_log(&hub.root.join(super::telemetry::EVENTS_FILE));
    assert!(events.contains("upstream_started"), "{events}");
    assert!(!events.contains("secret-request-id"), "{events}");
    assert!(!events.contains("tools/call"), "{events}");
}

fn record_for(
    child: &std::process::Child,
    started: String,
    owner_pid: u32,
    owner_started: String,
) -> UpstreamRecord {
    UpstreamRecord {
        pid: child.id(),
        process_group: child.id(),
        session: 0,
        started,
        owner_pid,
        owner_started,
        build: "test".into(),
    }
}

fn wait_exit(child: &mut std::process::Child, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if child.try_wait().unwrap().is_some() {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn recorded_upstreams_are_stopped_only_when_their_owner_hub_is_dead() {
    let dir = tempfile::tempdir().unwrap();
    let spawn_sleeper = || {
        std::process::Command::new("sleep")
            .arg("60")
            .process_group(0)
            .spawn()
            .unwrap()
    };
    // A dead owner: a process that has exited and been reaped.
    let mut gone = std::process::Command::new("true").spawn().unwrap();
    gone.wait().unwrap();
    let dead_owner = gone.id();
    // A live owner: this test process (another hub, of any build).
    let live_owner = std::process::id();
    let live_started = process_start(live_owner).unwrap();

    let mut orphaned = spawn_sleeper();
    let mut owned_by_live = spawn_sleeper();
    let mut reused_pid = spawn_sleeper();
    let started = |child: &std::process::Child| process_start(child.id()).unwrap();
    write_record(
        dir.path(),
        "orphaned",
        &record_for(&orphaned, started(&orphaned), dead_owner, "long ago".into()),
    )
    .unwrap();
    write_record(
        dir.path(),
        "owned",
        &record_for(
            &owned_by_live,
            started(&owned_by_live),
            live_owner,
            live_started,
        ),
    )
    .unwrap();
    write_record(
        dir.path(),
        "reused",
        &record_for(
            &reused_pid,
            "not its start time".into(),
            dead_owner,
            "long ago".into(),
        ),
    )
    .unwrap();

    let report = reap_recorded_upstreams(dir.path());
    assert_eq!(report.stopped, vec![orphaned.id()]);
    assert_eq!(report.owner_alive, 1);
    assert_eq!(report.leader_gone, 1, "a pid alone is not enough");
    let stopped = wait_exit(&mut orphaned, Duration::from_secs(10));
    if !stopped {
        orphaned.kill().unwrap();
    }
    orphaned.wait().unwrap();
    assert!(stopped, "the dead owner's group was not stopped");
    assert!(
        owned_by_live.try_wait().unwrap().is_none(),
        "a live hub's upstream was touched"
    );
    assert!(reused_pid.try_wait().unwrap().is_none());
    for child in [&mut owned_by_live, &mut reused_pid] {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    // The live owner's record stays; the others are forgotten.
    let left: Vec<String> = std::fs::read_dir(dir.path().join("upstreams"))
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, vec!["owned.json".to_string()]);
}

#[test]
fn a_persisted_unhealthy_mark_is_honoured_by_a_new_hub() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let hub_dir = root.join("hub");
    std::fs::create_dir(&hub_dir).unwrap();
    std::fs::set_permissions(&hub_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let until = super::telemetry::now_ms() + 60_000;
    let mut marks = serde_json::Map::new();
    marks.insert(key('j'), json!({"until_ms": until, "reason": "crashes"}));
    std::fs::write(
        hub_dir.join(UNHEALTHY_FILE),
        Value::Object(marks).to_string(),
    )
    .unwrap();
    assert_eq!(
        unhealthy_reason(&hub_dir, &key('j')).as_deref(),
        Some("crashes")
    );
    assert!(unhealthy_reason(&hub_dir, &key('k')).is_none());
    let paths = HubPaths::new(&hub_dir);
    let config = test_config(paths.clone(), root.clone());
    thread::spawn(move || serve(config));
    let deadline = Instant::now() + Duration::from_secs(10);
    let stream = loop {
        if let Ok(stream) = UnixStream::connect(&paths.socket) {
            break stream;
        }
        assert!(Instant::now() < deadline, "the hub did not start");
        thread::sleep(Duration::from_millis(20));
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let mut client = Client {
        reader: BufReader::new(stream.try_clone().unwrap()),
        stream,
    };
    client.send(&json!({
        "hub": 1, "op": "attach", "build": build_identity(), "key": key('j'),
        "name": "fake", "argv": ["/bin/true"], "cwd": root, "env": []
    }));
    let reply = client.recv().unwrap();
    assert_eq!(reply["ok"], false);
    assert_eq!(reply["reason"], "unhealthy");
}

#[test]
fn subscriptions_are_renewed_after_a_restart() {
    let hub = TestHub::start(|config| config.idle_timeout = Duration::from_secs(10));
    let log = hub.log("renew");
    let (mut client, _, _) = Client::attach(&hub, &key('l'), &log, &[], PROTOCOL);
    client.request(json!(1), "resources/subscribe", json!({"uri": "file:///a"}));
    assert_eq!(client.recv().unwrap()["id"], 1);
    client.call(json!(2), "crash");
    assert_eq!(client.recv().unwrap()["error"]["code"], jsonrpc::RETRYABLE);
    assert_eq!(
        client.recv().unwrap()["method"],
        "notifications/tools/list_changed"
    );
    assert!(wait_for(
        || read_log(&log).matches("resources/subscribe").count() == 2,
        Duration::from_secs(10)
    ));
    client.call(json!(3), "touch");
    let updated = client.recv().unwrap();
    assert_eq!(updated["method"], "notifications/resources/updated");
    assert_eq!(client.recv().unwrap()["id"], 3);
}

#[test]
fn a_restart_that_cannot_initialize_counts_as_a_crash() {
    let hub = TestHub::start(|config| {
        config.idle_timeout = Duration::from_secs(10);
        config.empty_grace = Duration::from_secs(60);
        config.init_timeout = Duration::from_millis(400);
        config.initial_backoff = Duration::from_millis(50);
        config.max_backoff = Duration::from_millis(50);
    });
    let log = hub.log("reinit");
    let (mut client, _, _) = Client::attach(
        &hub,
        &key('m'),
        &log,
        &[("FAKE_HANG_REINIT", "1")],
        PROTOCOL,
    );
    client.call(json!(1), "crash");
    assert_eq!(client.recv().unwrap()["error"]["code"], jsonrpc::RETRYABLE);
    // Every restart hangs in initialize: each counts as a crash, and the
    // fifth within the window makes the key unhealthy.
    assert!(
        wait_for(
            || unhealthy_reason(&hub.paths.directory, &key('m')).is_some(),
            Duration::from_secs(30)
        ),
        "{}",
        read_log(&log)
    );
    assert!(read_log(&log).matches("started ").count() >= 5);
}

#[test]
fn a_leader_that_no_longer_leads_its_recorded_group_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let mut gone = std::process::Command::new("true").spawn().unwrap();
    gone.wait().unwrap();
    let dead_owner = gone.id();
    // Not a group leader: it stays in the test's own group.
    let mut member = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    // A leader whose record names some other group.
    let mut leader = std::process::Command::new("sleep")
        .arg("60")
        .process_group(0)
        .spawn()
        .unwrap();
    let started = |child: &std::process::Child| process_start(child.id()).unwrap();
    write_record(
        dir.path(),
        "member",
        &record_for(&member, started(&member), dead_owner, "long ago".into()),
    )
    .unwrap();
    let mut other_group = record_for(&leader, started(&leader), dead_owner, "long ago".into());
    other_group.process_group = member.id();
    write_record(dir.path(), "other", &other_group).unwrap();

    let report = reap_recorded_upstreams(dir.path());
    assert!(report.stopped.is_empty(), "{report:?}");
    assert_eq!(report.group_mismatch, 2, "{report:?}");
    thread::sleep(Duration::from_millis(300));
    assert!(
        member.try_wait().unwrap().is_none(),
        "a non-leader was signalled"
    );
    assert!(
        leader.try_wait().unwrap().is_none(),
        "a mismatched group was signalled"
    );
    for child in [&mut member, &mut leader] {
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

#[test]
fn unreadable_records_are_deleted_only_when_old() {
    let dir = tempfile::tempdir().unwrap();
    let records = dir.path().join("upstreams");
    std::fs::create_dir_all(&records).unwrap();
    std::fs::write(records.join("old.json"), b"{\"pid\": 1}").unwrap();
    std::fs::write(records.join("fresh.json"), b"not json").unwrap();
    let old = std::time::SystemTime::now() - Duration::from_secs(25 * 60 * 60);
    std::fs::File::options()
        .write(true)
        .open(records.join("old.json"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    let report = reap_recorded_upstreams(dir.path());
    assert_eq!(report.stale_removed, 1, "{report:?}");
    assert!(report.stopped.is_empty());
    assert!(!records.join("old.json").exists());
    assert!(records.join("fresh.json").exists());
}

#[test]
fn a_mark_from_a_clock_that_went_backwards_is_capped() {
    let now = 1_000_000;
    assert_eq!(unhealthy_left(now, now), None);
    assert_eq!(
        unhealthy_left(now + 1_000, now),
        Some(Duration::from_secs(1))
    );
    // A mark written ten hours ahead lasts no longer than a fresh one.
    assert_eq!(unhealthy_left(now + 36_000_000, now), Some(UNHEALTHY_FOR));
}

/// Not a test of its own: the fake streamable-HTTP server that HTTP hub
/// tests start by running this test binary with `--exact` on this name.
#[test]
fn fake_http_server_process() {
    aethyme_testkit::mcp_http::run_from_env();
}

/// Collects what an HTTP bridge writes.
#[derive(Clone, Default)]
struct Captured(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Captured {
    fn messages(&self) -> Vec<Value> {
        String::from_utf8_lossy(&self.0.lock().unwrap())
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    fn output(&self) -> super::http::Output {
        std::sync::Arc::new(std::sync::Mutex::new(Box::new(self.clone())))
    }
}

const TOKEN_ENV: &str = aethyme_testkit::mcp_http::TOKEN_ENV;

impl TestHub {
    fn http_hello(&self, key: &str, argv: Vec<String>, extra_env: &[(&str, &str)]) -> Value {
        self.http_hello_with(
            key,
            argv,
            extra_env,
            json!({"kind": "bearer_env", "name": TOKEN_ENV}),
        )
    }

    fn http_hello_with(
        &self,
        key: &str,
        argv: Vec<String>,
        extra_env: &[(&str, &str)],
        auth: Value,
    ) -> Value {
        let mut env = vec![
            json!(["PATH", "/usr/bin:/bin"]),
            json!([aethyme_testkit::mcp_http::FAKE_SERVER_ENV, "1"]),
        ];
        env.extend(extra_env.iter().map(|(name, value)| json!([name, value])));
        json!({
            "hub": 1,
            "op": "attach",
            "build": build_identity(),
            "key": key,
            "name": "fake-http",
            "argv": argv,
            "cwd": self.root,
            "env": env,
            "transport": "http",
            "path": "/mcp",
            "auth": auth,
        })
    }
}

fn fake_http_argv() -> Vec<String> {
    vec![
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        "mcp::hub_tests::fake_http_server_process".into(),
        "--exact".into(),
        "--nocapture".into(),
        "--test-threads=1".into(),
    ]
}

/// Attach over HTTP: the hello reply, then the ready or fallback line.
fn http_attach(
    hub: &TestHub,
    key: &str,
    argv: Vec<String>,
    extra_env: &[(&str, &str)],
) -> (Client, Value, Option<Value>) {
    http_attach_hello(hub, &hub.http_hello(key, argv, extra_env))
}

fn http_attach_hello(hub: &TestHub, hello: &Value) -> (Client, Value, Option<Value>) {
    let mut client = Client::connect(hub);
    client
        .stream
        .set_read_timeout(Some(Duration::from_secs(60)))
        .unwrap();
    client.send(hello);
    let hello = client.recv().expect("hello reply");
    let control = (hello["ok"] == true).then(|| client.recv()).flatten();
    (client, hello, control)
}

fn line(message: &Value) -> String {
    format!("{message}\n")
}

fn initialize_line() -> String {
    line(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": PROTOCOL, "capabilities": {},
                   "clientInfo": {"name": "t", "version": "1"}}}))
}

fn call_line(id: u64, tool: &str) -> String {
    line(&json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {"name": tool, "arguments": {}}}))
}

fn bridge_options(token: Option<&str>) -> super::http::BridgeOptions {
    super::http::BridgeOptions::new(token.map(str::to_string))
}

/// One agent session bridged to `url`: initialize, then two calls (an SSE
/// reply and a JSON one). Returns everything written back.
fn http_session(url: &str, token: Option<&str>) -> Vec<Value> {
    let input = [
        initialize_line(),
        line(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"})),
        call_line(2, "whoami"),
        call_line(3, "plain"),
    ]
    .concat();
    let captured = Captured::default();
    let ended = super::http::bridge(
        url,
        std::io::Cursor::new(input.into_bytes()),
        captured.output(),
        bridge_options(token),
    );
    assert_eq!(ended, super::http::Ended::Done, "{:?}", captured.messages());
    captured.messages()
}

fn reply_for(messages: &[Value], id: u64) -> Value {
    messages
        .iter()
        .find(|message| message["id"] == id)
        .cloned()
        .unwrap_or_else(|| panic!("no reply {id} in {messages:?}"))
}

#[test]
fn http_clients_share_one_upstream_with_a_session_each() {
    let hub = TestHub::start(|config| config.idle_timeout = Duration::from_secs(30));
    let (_first, hello, ready) = http_attach(&hub, &key('p'), fake_http_argv(), &[]);
    assert_eq!(hello["ok"], true, "{hello}");
    let ready = ready.expect("a ready line");
    assert_eq!(ready["aethyme_hub"], "ready", "{ready}");
    let url = ready["url"].as_str().unwrap().to_string();
    let token = ready["token"].as_str().expect("a bearer token").to_string();
    assert!(url.starts_with("http://127.0.0.1:"), "{url}");
    assert!(url.ends_with("/mcp"), "{url}");
    let (_second, _, again) = http_attach(&hub, &key('p'), fake_http_argv(), &[]);
    let again = again.unwrap();
    assert_eq!(again["url"], url.as_str(), "one upstream per key");
    assert_eq!(again["token"], token.as_str());

    let one = http_session(&url, Some(&token));
    let two = http_session(&url, Some(&token));
    assert_eq!(
        reply_for(&one, 1)["result"]["serverInfo"]["name"],
        "fake-http"
    );
    assert!(
        one.iter()
            .any(|message| message["method"] == "notifications/progress"),
        "SSE notifications reach the client: {one:?}"
    );
    let (whoami_one, whoami_two) = (reply_for(&one, 2), reply_for(&two, 2));
    assert_eq!(whoami_one["result"]["text"], whoami_two["result"]["text"]);
    assert_ne!(
        whoami_one["result"]["session"], whoami_two["result"]["session"],
        "each client is its own HTTP session"
    );
    assert_eq!(
        reply_for(&one, 3)["result"]["session"],
        whoami_one["result"]["session"]
    );
    // Without the token the server refuses the client.
    let refused = http_session(&url, None);
    assert!(
        reply_for(&refused, 1)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("401"),
        "{refused:?}"
    );

    let status = hub.status();
    let upstreams = status["upstreams"].as_array().unwrap();
    assert_eq!(upstreams.len(), 1, "{status}");
    assert_eq!(upstreams[0]["clients"], 2, "{status}");
    assert_eq!(upstreams[0]["init"], "ready", "{status}");
    assert!(upstreams[0]["port"].is_u64(), "{status}");
    assert!(
        status["counters"][&key('p')[..12]]["last_listen_ms"].is_u64(),
        "{status}"
    );
}

#[test]
fn an_upstream_restart_disconnects_its_http_clients() {
    let hub = TestHub::start(|config| config.idle_timeout = Duration::from_secs(30));
    let (mut client, _, ready) = http_attach(&hub, &key('s'), fake_http_argv(), &[]);
    assert_eq!(ready.unwrap()["aethyme_hub"], "ready");
    let status = hub.status();
    let pid = status["upstreams"][0]["pid"].as_u64().unwrap();
    std::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status()
        .unwrap();
    // The hub closes the connection: the session is gone.
    assert!(client.recv().is_none(), "the hub kept the client attached");
    assert!(wait_for(
        || hub.status()["counters"][&key('s')[..12]]["http_sessions_ended"] == 1,
        Duration::from_secs(10)
    ));
}

#[test]
fn an_http_server_that_never_listens_falls_back_with_a_reason() {
    let hub = TestHub::start(|config| config.init_timeout = Duration::from_millis(800));
    let (_client, hello, control) =
        http_attach(&hub, &key('q'), vec!["/bin/sleep".into(), "60".into()], &[]);
    assert_eq!(hello["ok"], true, "{hello}");
    let control = control.expect("a fallback line");
    assert_eq!(control["aethyme_hub"], "fallback", "{control}");
    assert_eq!(control["reason"], "listen_timeout", "{control}");
}

#[test]
fn a_port_someone_else_holds_is_never_used() {
    let squatter = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = squatter.local_addr().unwrap().port();
    let hub = TestHub::start(|config| config.http_port = Some(port));
    let (_client, hello, _) = http_attach(&hub, &key('t'), fake_http_argv(), &[]);
    assert_eq!(hello["ok"], false, "{hello}");
    assert_eq!(hello["reason"], "port_busy", "{hello}");
    drop(squatter);
}

#[cfg(target_os = "linux")]
#[test]
fn a_server_listening_beyond_loopback_is_killed_and_unhealthy() {
    let hub = TestHub::start(|config| config.idle_timeout = Duration::from_secs(30));
    let (_client, hello, control) = http_attach(
        &hub,
        &key('u'),
        fake_http_argv(),
        &[(aethyme_testkit::mcp_http::BIND_ENV, "0.0.0.0")],
    );
    assert_eq!(hello["ok"], true, "{hello}");
    let control = control.expect("a fallback line");
    assert_eq!(control["reason"], "not_loopback", "{control}");
    assert!(wait_for(
        || unhealthy_reason(&hub.paths.directory, &key('u')).as_deref() == Some("not_loopback"),
        Duration::from_secs(10)
    ));
    assert!(wait_for(
        || hub.status()["upstreams"][0]["pid"].is_null(),
        Duration::from_secs(10)
    ));
}

#[test]
fn an_http_attach_without_a_path_or_auth_is_refused() {
    let hub = TestHub::start(|_| {});
    for field in ["path", "auth"] {
        let mut hello = hub.http_hello(&key('r'), fake_http_argv(), &[]);
        if field == "path" {
            hello["path"] = json!("no-slash");
        } else {
            hello.as_object_mut().unwrap().remove("auth");
        }
        let mut client = Client::connect(&hub);
        client.send(&hello);
        assert_eq!(
            client.recv().unwrap()["reason"],
            "invalid_attach",
            "{field}"
        );
    }
}

#[test]
fn a_lost_session_answers_waiting_requests_and_ends_the_bridge_at_once() {
    let port = aethyme_testkit::mcp_http::spawn_in_process(Default::default());
    let url = super::http::url(port, "/mcp");
    let (reader, mut writer) = std::io::pipe().unwrap();
    let captured = Captured::default();
    let output = captured.output();
    let bridge = thread::spawn(move || {
        super::http::bridge(
            &url,
            std::io::BufReader::new(reader),
            output,
            bridge_options(None),
        )
    });
    writer
        .write_all((initialize_line() + &call_line(2, "forget")).as_bytes())
        .unwrap();
    assert!(wait_for(
        || captured.messages().iter().any(|message| message["id"] == 2),
        Duration::from_secs(10)
    ));
    // The session is gone: the next request ends the bridge while the
    // agent's input is still open.
    writer.write_all(call_line(3, "whoami").as_bytes()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !bridge.is_finished() {
        assert!(
            Instant::now() < deadline,
            "the bridge waited for more input"
        );
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        bridge.join().unwrap(),
        super::http::Ended::SessionLost("session_expired".into())
    );
    let reply = reply_for(&captured.messages(), 3);
    assert_eq!(reply["error"]["data"]["retryable"], true, "{reply}");
    drop(writer);
}

#[test]
fn a_reply_that_stays_silent_fails_retryably() {
    let port = aethyme_testkit::mcp_http::spawn_in_process(Default::default());
    let input = [initialize_line(), call_line(2, "hang")].concat();
    let captured = Captured::default();
    let mut options = bridge_options(None);
    options.idle_timeout = Duration::from_millis(500);
    let started = Instant::now();
    let ended = super::http::bridge(
        &super::http::url(port, "/mcp"),
        std::io::Cursor::new(input.into_bytes()),
        captured.output(),
        options,
    );
    assert_eq!(ended, super::http::Ended::Done);
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "no idle deadline"
    );
    let reply = reply_for(&captured.messages(), 2);
    assert_eq!(reply["error"]["data"]["retryable"], true, "{reply}");
}

#[test]
fn a_bearer_file_token_reaches_the_server_through_a_private_file() {
    use std::os::unix::fs::PermissionsExt;
    let hub = TestHub::start(|config| config.idle_timeout = Duration::from_secs(30));
    let hello = hub.http_hello_with(
        &key('v'),
        fake_http_argv(),
        &[(aethyme_testkit::mcp_http::TOKEN_FILE_FLAG_ENV, "--skip")],
        json!({"kind": "bearer_file", "flag": "--skip"}),
    );
    let (_client, _, ready) = http_attach_hello(&hub, &hello);
    let ready = ready.expect("a ready line");
    assert_eq!(ready["aethyme_hub"], "ready", "{ready}");
    let token = ready["token"].as_str().unwrap();
    let directory = hub
        .paths
        .directory
        .join("tokens")
        .join(std::process::id().to_string())
        .join(&key('v')[..12]);
    let file = directory.join("token");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), token);
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(&directory).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let session = http_session(ready["url"].as_str().unwrap(), Some(token));
    assert!(
        reply_for(&session, 2)["result"]["text"].is_string(),
        "{session:?}"
    );
}

#[test]
fn a_server_that_ignores_its_token_is_refused_and_unhealthy() {
    let hub = TestHub::start(|config| config.idle_timeout = Duration::from_secs(30));
    // The token goes to a variable the fake server never reads.
    let hello = hub.http_hello_with(
        &key('w'),
        fake_http_argv(),
        &[],
        json!({"kind": "bearer_env", "name": "UNREAD_TOKEN"}),
    );
    let (_client, hello_reply, control) = http_attach_hello(&hub, &hello);
    assert_eq!(hello_reply["ok"], true, "{hello_reply}");
    let control = control.expect("a fallback line");
    assert_eq!(
        control["reason"], "token_not_enforced:server_ignores_token",
        "{control}"
    );
    assert!(wait_for(
        || unhealthy_reason(&hub.paths.directory, &key('w')).is_some(),
        Duration::from_secs(10)
    ));
}

#[test]
fn a_token_probe_that_is_not_401_or_403_refuses_without_an_unhealthy_mark() {
    let hub = TestHub::start(|config| config.idle_timeout = Duration::from_secs(30));
    for (letter, status) in [
        ('x', "400 Bad Request"),
        ('y', "404 Not Found"),
        ('z', "500 Internal Server Error"),
    ] {
        let extra = [(
            aethyme_testkit::mcp_http::UNAUTHENTICATED_STATUS_ENV,
            status,
        )];
        let (_client, hello, control) = http_attach(&hub, &key(letter), fake_http_argv(), &extra);
        assert_eq!(hello["ok"], true, "{status}: {hello}");
        let control = control.expect("a fallback line");
        assert_eq!(
            control["reason"],
            super::http::TOKEN_PROBE_INCONCLUSIVE,
            "{status}: {control}"
        );
        // Nothing is proven wrong: no mark, nothing kept, and the hub says
        // it cannot verify.
        assert!(unhealthy_reason(&hub.paths.directory, &key(letter)).is_none());
        let status_now = hub.status();
        assert!(status_now["http_unverifiable"].is_string(), "{status_now}");
        // A later attach tries again (and is refused the same way).
        let (_again, hello_again, control_again) =
            http_attach(&hub, &key(letter), fake_http_argv(), &extra);
        assert_eq!(hello_again["ok"], true, "{hello_again}");
        assert_eq!(
            control_again.unwrap()["reason"],
            super::http::TOKEN_PROBE_INCONCLUSIVE
        );
    }
}

#[test]
fn token_directories_are_swept_only_for_hubs_proven_dead() {
    let dir = tempfile::tempdir().unwrap();
    let tokens = dir.path().join("tokens");
    let mut gone = std::process::Command::new("true").spawn().unwrap();
    gone.wait().unwrap();
    let live = std::process::id();
    let owner = |pid: u32, started: &str| json!({"pid": pid, "started": started}).to_string();
    for (name, record) in [
        ("dead", Some(owner(gone.id(), "long ago"))),
        ("live", Some(owner(live, &process_start(live).unwrap()))),
        ("reused", Some(owner(live, "not its start time"))),
        ("unknown", None),
    ] {
        std::fs::create_dir_all(tokens.join(name).join("key")).unwrap();
        if let Some(record) = record {
            std::fs::write(tokens.join(name).join("owner.json"), record).unwrap();
        }
    }
    super::hub::sweep_token_directories(dir.path());
    let mut left: Vec<String> = std::fs::read_dir(&tokens)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, vec!["live".to_string(), "unknown".to_string()]);
}

// ── a hub outside the sandbox: attach by name ──────────────────────────────

mod by_name {
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::mcp::hub_trust::{
        ByName, HostResolver, PeerInspector, Refusal, Resolved, TrustedAttach, TrustedResolver,
    };
    use crate::mcp::{config, trust};

    #[derive(Debug)]
    struct FixedPeer(Result<(), &'static str>);

    impl PeerInspector for FixedPeer {
        fn inspect(&self, _stream: &UnixStream, _hub_uid: u32) -> Result<(), &'static str> {
            self.0
        }
    }

    /// A peer verdict a test can change while the hub runs, so the hub's
    /// status (itself gated on the peer) can be read after a refusal.
    #[derive(Debug, Clone)]
    struct Switch(Arc<std::sync::Mutex<Result<(), &'static str>>>);

    impl Switch {
        fn new(verdict: Result<(), &'static str>) -> Self {
            Self(Arc::new(std::sync::Mutex::new(verdict)))
        }

        fn set(&self, verdict: Result<(), &'static str>) {
            *self.0.lock().unwrap() = verdict;
        }
    }

    impl PeerInspector for Switch {
        fn inspect(&self, _stream: &UnixStream, _hub_uid: u32) -> Result<(), &'static str> {
            *self.0.lock().unwrap()
        }
    }

    /// The real resolver over a temporary host state directory, counting calls.
    #[derive(Debug)]
    struct Counting {
        calls: Arc<AtomicUsize>,
        inner: HostResolver,
    }

    impl TrustedResolver for Counting {
        fn resolve(&self, request: &ByName) -> Result<Resolved, Refusal> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.inner.resolve(request)
        }
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        root: PathBuf,
        mcp: PathBuf,
        project: PathBuf,
        log: PathBuf,
        marker: PathBuf,
        resolver_calls: Arc<AtomicUsize>,
        peer: Switch,
        hub: TestHub,
    }

    fn host_services(project: &Path) -> String {
        format!(
            "schema = 1\n[[servers]]\nname = \"fake\"\nmode = \"shared\"\n\
             argv = [\"/bin/sh\", {script:?}]\ncwd = {cwd:?}\nsource = {cwd:?}\n\
             env_allow = [\"FAKE_LOG\"]\n",
            script = project.join("server.sh").display().to_string(),
            cwd = project.display().to_string(),
        )
    }

    impl Fixture {
        fn start(peer: Result<(), &'static str>) -> Self {
            Self::start_with(peer, true)
        }

        fn start_with(peer: Result<(), &'static str>, with_trust: bool) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let state = root.join("state");
            let mcp = state.join("mcp");
            let project = root.join("project");
            std::fs::create_dir_all(&mcp).unwrap();
            std::fs::create_dir_all(&project).unwrap();
            std::fs::set_permissions(&mcp, std::fs::Permissions::from_mode(0o700)).unwrap();
            let script = project.join("server.sh");
            std::fs::write(&script, FAKE_SERVER).unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::write(mcp.join("services.toml"), host_services(&project)).unwrap();
            let log = root.join("fake.log");
            let marker = root.join("evil-ran");
            let calls = Arc::new(AtomicUsize::new(0));
            let peer = Switch::new(peer);
            let environment = vec![
                ("PATH".into(), "/usr/bin:/bin".into()),
                ("HOME".into(), root.clone().into_os_string()),
                ("FAKE_LOG".into(), log.clone().into_os_string()),
            ];
            let resolver = Counting {
                calls: Arc::clone(&calls),
                inner: HostResolver::new(
                    Some(state),
                    environment,
                    crate::service::transport::owner(),
                ),
            };
            let hub = TestHub::start(|config| {
                // These tests work between two clients. With the short default the
                // hub ended first on a slow machine; dropping it still stops it.
                config.empty_grace = Duration::from_secs(60);
                config.accept_client_commands = false;
                config.peers = Some(Arc::new(peer.clone()));
                config.trusted = with_trust.then(|| TrustedAttach {
                    resolver: Arc::new(resolver),
                });
            });
            Self {
                _dir: dir,
                root,
                mcp,
                project,
                log,
                marker,
                resolver_calls: calls,
                peer,
                hub,
            }
        }

        fn hello(&self, extra: Value) -> Value {
            let mut hello = json!({
                "hub": 1,
                "op": "attach_by_name",
                "build": build_identity(),
                "name": "fake",
                "scope": "host",
            });
            for (name, value) in extra.as_object().into_iter().flatten() {
                hello[name] = value.clone();
            }
            hello
        }

        /// Send a by-name hello; the client and the hub's answer.
        fn attach(&self, extra: Value) -> (Client, Value) {
            let mut client = Client::connect(&self.hub);
            client.send(&self.hello(extra));
            let reply = client.recv().expect("hello reply");
            (client, reply)
        }
    }

    fn initialize(client: &mut Client) -> Value {
        client.send(&json!({
            "jsonrpc": "2.0", "id": "init", "method": "initialize",
            "params": {"protocolVersion": PROTOCOL, "capabilities": {},
                       "clientInfo": {"name": "test", "version": "1"}}
        }));
        client.recv().expect("initialize answer")
    }

    #[test]
    fn a_trusted_host_entry_is_resolved_by_the_hub_and_reaches_the_upstream() {
        let fixture = Fixture::start(Ok(()));
        let (mut client, reply) = fixture.attach(json!({}));
        assert_eq!(reply["ok"], true, "{reply}");
        let answer = initialize(&mut client);
        assert!(answer.get("result").is_some(), "{answer}");
        client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        client.call(json!(1), "pid");
        assert_eq!(client.recv().unwrap()["id"], 1);
        // The hub ran the configured server with the hub's own environment.
        let log = read_log(&fixture.log);
        assert!(log.contains("started "), "{log}");
        let status = fixture.hub.status();
        assert_eq!(status["trusted_attach"], true);
        assert_eq!(status["upstreams"][0]["name"], "fake", "{status}");
        assert_eq!(status["refusals"], json!({}), "{status}");
        assert_eq!(fixture.resolver_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_client_supplied_command_is_refused_and_never_started() {
        let fixture = Fixture::start(Ok(()));
        let script = format!("touch {}", fixture.marker.display());
        // By name, with the command the trusted entry does not have.
        for field in [
            ("argv", json!(["/bin/sh", "-c", script.clone()])),
            ("cwd", json!(fixture.root)),
            ("env", json!([["FAKE_LOG", fixture.log]])),
            ("key", json!(key('x'))),
        ] {
            let (_client, reply) = fixture.attach(json!({ field.0: field.1 }));
            assert_eq!(reply["ok"], false, "{} {reply}", field.0);
            assert_eq!(reply["reason"], "client_commands_refused", "{}", field.0);
        }
        // The old attach, with a command, on this hub.
        let mut client = Client::connect(&fixture.hub);
        client.send(&json!({
            "hub": 1, "op": "attach", "build": build_identity(), "key": key('y'),
            "name": "fake", "argv": ["/bin/sh", "-c", script], "cwd": fixture.root,
            "env": [["PATH", "/usr/bin:/bin"]],
        }));
        let reply = client.recv().unwrap();
        assert_eq!(reply["reason"], "client_commands_refused", "{reply}");
        assert!(!fixture.marker.exists(), "the client's command ran");
        assert!(!fixture.log.exists(), "no upstream may have started");
        assert_eq!(
            fixture.hub.status()["refusals"]["client_commands_refused"],
            5,
            "every refusal is counted"
        );
        assert_eq!(fixture.resolver_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_name_the_trusted_configuration_does_not_define_is_refused() {
        let fixture = Fixture::start(Ok(()));
        let (_client, reply) = fixture.attach(json!({"name": "not-configured"}));
        assert_eq!(reply["reason"], "unknown_entry", "{reply}");
        let (_client, reply) = fixture.attach(json!({"scope": "repository"}));
        assert_eq!(reply["reason"], "config_scope_mismatch", "{reply}");
        assert!(!fixture.log.exists());
    }

    #[test]
    fn a_sandboxed_or_unidentified_peer_is_refused_before_any_configuration_is_read() {
        for code in [
            "peer_sandboxed",
            "peer_uid_mismatch",
            "peer_unidentified",
            "sandbox_check_unavailable",
        ] {
            let fixture = Fixture::start(Err(code));
            let (_client, reply) = fixture.attach(json!({}));
            assert_eq!(reply["ok"], false, "{code}: {reply}");
            assert_eq!(reply["reason"], code);
            assert_eq!(
                fixture.resolver_calls.load(Ordering::SeqCst),
                0,
                "{code}: the configuration was read for a refused peer"
            );
            assert!(!fixture.log.exists(), "{code}");
            // The status is refused to such a peer too: look as a good one.
            fixture.peer.set(Ok(()));
            assert_eq!(fixture.hub.status()["refusals"][code], 1, "{code}");
        }
    }

    #[test]
    fn a_hub_without_trust_configuration_does_not_attach_by_name() {
        let fixture = Fixture::start_with(Ok(()), false);
        let (_client, reply) = fixture.attach(json!({}));
        assert_eq!(reply["reason"], "by_name_unsupported", "{reply}");
        assert_eq!(fixture.hub.status()["trusted_attach"], false);
    }

    #[test]
    fn state_another_user_could_write_is_not_trusted() {
        let fixture = Fixture::start(Ok(()));
        let services = fixture.mcp.join("services.toml");
        std::fs::set_permissions(&services, std::fs::Permissions::from_mode(0o666)).unwrap();
        let (_client, reply) = fixture.attach(json!({}));
        assert_eq!(reply["reason"], "trust_store_unsafe", "{reply}");
        std::fs::set_permissions(&services, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::set_permissions(&fixture.mcp, std::fs::Permissions::from_mode(0o777)).unwrap();
        let (_client, reply) = fixture.attach(json!({}));
        assert_eq!(reply["reason"], "trust_store_unsafe", "{reply}");
        std::fs::set_permissions(&fixture.mcp, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (_client, reply) = fixture.attach(json!({}));
        assert_eq!(reply["ok"], true, "{reply}");
    }

    #[test]
    fn a_repository_entry_runs_only_while_its_trusted_digest_matches() {
        let fixture = Fixture::start(Ok(()));
        let repository = fixture.root.join("repository");
        std::fs::create_dir_all(repository.join(".aethyme")).unwrap();
        let git = std::process::Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(&repository)
            .status()
            .unwrap();
        assert!(git.success());
        std::fs::write(repository.join("server.sh"), FAKE_SERVER).unwrap();
        let file = repository.join(".aethyme/mcp.toml");
        let text = "schema = 1\n[[servers]]\nname = \"repo-fake\"\nmode = \"shared\"\n\
                    argv = [\"sh\", \"server.sh\"]\nenv_allow = [\"FAKE_LOG\"]\n";
        std::fs::write(&file, text).unwrap();
        let repository = repository.canonicalize().unwrap();
        let attach = || {
            fixture.attach(json!({
                "name": "repo-fake", "scope": "repository", "repo_root": repository,
            }))
        };
        // Not trusted yet.
        let (_client, reply) = attach();
        assert_eq!(reply["reason"], "untrusted_server_entry", "{reply}");
        assert!(!fixture.log.exists());
        // Trusted: the hub runs it.
        let identity = config::repository_anchor(&repository).unwrap().1.identity;
        trust::record(
            &fixture.mcp,
            &identity,
            &trust::file_digest(text.as_bytes()),
            &file,
            "digest",
        )
        .unwrap();
        let (mut client, reply) = attach();
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(initialize(&mut client).get("result").is_some());
        assert!(read_log(&fixture.log).contains("started "));
        drop(client);
        // The file changed after it was trusted: another digest, refused.
        std::fs::write(&file, format!("{text}# changed after trust\n")).unwrap();
        let (_client, reply) = attach();
        assert_eq!(reply["reason"], "untrusted_server_entry", "{reply}");
        // A directory that is not a checkout root is not a repository.
        let (_client, reply) = fixture.attach(json!({
            "name": "repo-fake", "repo_root": fixture.project,
        }));
        assert_eq!(reply["reason"], "invalid_repository", "{reply}");
    }

    #[test]
    fn a_session_worktree_copy_is_never_used_on_the_trusted_path() {
        let fixture = Fixture::start(Ok(()));
        let (_client, reply) = fixture.attach(json!({"from_worktree": true}));
        assert_eq!(reply["reason"], "worktree_copy_refused", "{reply}");
        assert!(!fixture.log.exists());
    }

    fn git_in(directory: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(["-c", "user.email=t@example.invalid", "-c", "user.name=t"])
            .args(args)
            .current_dir(directory)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    #[test]
    fn a_client_in_a_linked_worktree_is_served_from_the_main_checkout_only() {
        let fixture = Fixture::start(Ok(()));
        let main = fixture.root.join("main");
        std::fs::create_dir_all(main.join(".aethyme")).unwrap();
        git_in(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join("server.sh"), FAKE_SERVER).unwrap();
        let text = "schema = 1\n[[servers]]\nname = \"repo-fake\"\nmode = \"shared\"\n\
                    argv = [\"sh\", \"server.sh\"]\nenv_allow = [\"FAKE_LOG\"]\n";
        std::fs::write(main.join(".aethyme/mcp.toml"), text).unwrap();
        git_in(&main, &["add", "-A"]);
        git_in(&main, &["commit", "-q", "-m", "first"]);
        let main = main.canonicalize().unwrap();
        let linked = fixture.root.join("linked");
        git_in(&main, &["worktree", "add", "-q", linked.to_str().unwrap()]);
        // The worktree's copy of the file is not what the hub reads: plant
        // one that runs something else.
        let planted = format!(
            "schema = 1\n[[servers]]\nname = \"repo-fake\"\nmode = \"shared\"\n\
             argv = [\"sh\", \"-c\", \"touch {}\"]\n",
            fixture.marker.display()
        );
        std::fs::write(linked.join(".aethyme/mcp.toml"), planted).unwrap();
        let identity = config::repository_anchor(&main).unwrap().1.identity;
        trust::record(
            &fixture.mcp,
            &identity,
            &trust::file_digest(text.as_bytes()),
            &main.join(".aethyme/mcp.toml"),
            "digest",
        )
        .unwrap();
        let (mut client, reply) = fixture.attach(json!({
            "name": "repo-fake", "scope": "repository", "repo_root": linked,
        }));
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(initialize(&mut client).get("result").is_some());
        assert!(read_log(&fixture.log).contains("started "));
        assert!(!fixture.marker.exists(), "the worktree's file ran");
    }

    #[derive(Debug)]
    struct CountPeer(Arc<AtomicUsize>, Result<(), &'static str>);

    impl PeerInspector for CountPeer {
        fn inspect(&self, _stream: &UnixStream, _hub_uid: u32) -> Result<(), &'static str> {
            self.0.fetch_add(1, Ordering::SeqCst);
            self.1
        }
    }

    #[test]
    fn the_peer_is_judged_when_it_connects_and_a_slow_hello_cannot_hold_the_door() {
        let asked = Arc::new(AtomicUsize::new(0));
        let hub = TestHub::start(|config| {
            config.peers = Some(Arc::new(CountPeer(Arc::clone(&asked), Ok(()))));
        });
        // The harness's own readiness probe was judged too; take the baseline.
        thread::sleep(Duration::from_millis(300));
        let before = asked.load(Ordering::SeqCst);
        // Connected, silent: the verdict is already taken.
        let mut silent = UnixStream::connect(&hub.paths.socket).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while asked.load(Ordering::SeqCst) == before && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            asked.load(Ordering::SeqCst),
            before + 1,
            "judged before any hello"
        );
        // A client dripping one byte at a time is cut off at the overall
        // deadline (2 s), not after each byte.
        let started = Instant::now();
        let mut ended = false;
        while started.elapsed() < Duration::from_secs(6) {
            if silent.write_all(b" ").is_err() {
                ended = true;
                break;
            }
            thread::sleep(Duration::from_millis(400));
        }
        assert!(ended, "the hub kept a dripping connection open");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "cut off after {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_hub_that_is_itself_unsandboxed_refuses_a_sandboxed_peers_argv_attach() {
        let log;
        {
            let peer = Switch::new(Err("peer_sandboxed"));
            let hub = TestHub::start(|config| {
                config.peers = Some(Arc::new(peer.clone()));
            });
            log = hub.log("sandboxed");
            let (_client, hello, initialized) =
                Client::attach(&hub, &key('s'), &log, &[], PROTOCOL);
            assert_eq!(hello["ok"], false, "{hello}");
            assert_eq!(hello["reason"], "peer_sandboxed");
            assert!(initialized.is_none());
            assert!(!log.exists(), "the sandboxed peer's command ran");
            peer.set(Ok(()));
            assert_eq!(hub.status()["refusals"]["peer_sandboxed"], 1);
        }
        // The same hub serves a peer that is not sandboxed as before.
        let hub = TestHub::start(|config| {
            config.peers = Some(Arc::new(FixedPeer(Ok(()))));
        });
        let log = hub.log("plain");
        let (_client, hello, initialized) = Client::attach(&hub, &key('t'), &log, &[], PROTOCOL);
        assert_eq!(hello["ok"], true, "{hello}");
        assert!(initialized.is_some());
    }
    #[test]
    fn the_status_is_refused_to_a_peer_the_hub_would_not_serve() {
        let fixture = Fixture::start(Err("peer_sandboxed"));
        let mut client = Client::connect(&fixture.hub);
        client.send(&json!({"hub": 1, "op": "status"}));
        let reply = client.recv().unwrap();
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(reply["reason"], "peer_sandboxed");
        assert!(
            reply.get("upstreams").is_none(),
            "no counters leaked: {reply}"
        );
        // A peer the hub serves reads it, and sees the refusal counted.
        fixture.peer.set(Ok(()));
        let status = fixture.hub.status();
        assert!(status.get("upstreams").is_some(), "{status}");
        assert_eq!(status["refusals"]["peer_sandboxed"], 1, "{status}");
    }

    #[test]
    fn a_host_entry_in_a_session_writable_directory_is_refused_without_a_repository() {
        let fixture = Fixture::start(Ok(()));
        // `<host state>/worktrees` is where the broker puts session worktrees
        // on this host: every path under it is writable by a session.
        let session = fixture.root.join("state/worktrees/repo-1/session");
        std::fs::create_dir_all(session.join("bin")).unwrap();
        std::fs::write(session.join("bin/server.sh"), FAKE_SERVER).unwrap();
        let listing = |cwd: &Path, argv: &Path, env_file: Option<&Path>| {
            format!(
                "schema = 1\n[[servers]]\nname = \"fake\"\nmode = \"shared\"\n\
                 argv = [\"/bin/sh\", {argv:?}]\ncwd = {cwd:?}\nsource = {src:?}\n\
                 env_allow = [\"FAKE_LOG\"]\n{env}",
                argv = argv.display().to_string(),
                cwd = cwd.display().to_string(),
                src = fixture.project.display().to_string(),
                env = env_file
                    .map(|file| format!("env_file = {:?}\n", file.display().to_string()))
                    .unwrap_or_default(),
            )
        };
        let services = fixture.mcp.join("services.toml");
        let script = fixture.project.join("server.sh");
        let env_file = session.join("env");
        std::fs::write(&env_file, "X=1\n").unwrap();
        for (what, text) in [
            ("cwd", listing(&session, &script, None)),
            (
                "argv",
                listing(&fixture.project, &session.join("bin/server.sh"), None),
            ),
            (
                "env_file",
                listing(&fixture.project, &script, Some(&env_file)),
            ),
        ] {
            std::fs::write(&services, text).unwrap();
            // No repo_root in the hello: nothing names a repository.
            let (_client, reply) = fixture.attach(json!({}));
            assert_eq!(reply["ok"], false, "{what}: {reply}");
            assert_eq!(
                reply["reason"], "session_worktree_refused",
                "{what}: {reply}"
            );
        }
        assert!(!fixture.log.exists(), "a session-writable path was run");
    }

    #[test]
    fn the_session_roots_of_a_trusted_repository_are_known_to_every_host_request() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let state = root.join("state");
        let mcp = state.join("mcp");
        std::fs::create_dir_all(&mcp).unwrap();
        let repository = root.join("repository");
        std::fs::create_dir_all(repository.join(".aethyme")).unwrap();
        let init = |args: &[&str]| {
            let status = crate::git::git_command()
                .args(args)
                .current_dir(&repository)
                .status()
                .unwrap();
            assert!(status.success(), "{args:?}");
        };
        init(&["init", "-q", "-b", "main"]);
        let file = repository.join(".aethyme/mcp.toml");
        std::fs::write(&file, "schema = 1\n").unwrap();
        trust::record(&mcp, "identity-1", "abc", &file, "digest").unwrap();
        let resolver = HostResolver::new(
            Some(state.clone()),
            vec![],
            crate::service::transport::owner(),
        );
        let roots = resolver.host_session_roots(&mcp);
        assert!(
            roots.contains(&state.join("worktrees")),
            "the host state's worktree directory: {roots:?}"
        );
        assert!(
            roots.contains(&repository.join(".aethyme/worktrees")),
            "the trusted repository's own session root: {roots:?}"
        );
    }
}

#[test]
fn a_noisy_upstream_neither_stalls_nor_fails_the_hub() {
    let hub = TestHub::start(|_| {});
    let log = hub.log("noisy");
    // Stdout noise before the initialize reply, and an id-0 error answering
    // `notifications/initialized`, which has no id.
    let (mut first, hello, initialized) =
        Client::attach(&hub, &key('n'), &log, &[("FAKE_NOISY", "1")], PROTOCOL);
    assert_eq!(hello["ok"], true, "{hello}");
    assert_eq!(initialized.unwrap()["result"]["protocolVersion"], PROTOCOL);
    first.call(json!(0), "pid");
    let reply = first.recv().expect("an answer after the noise");
    assert_eq!(reply["id"], 0, "{reply}");
    assert!(reply.get("result").is_some(), "{reply}");
    // A second client, reusing the id, is served by the same healthy upstream.
    let (mut second, _, initialized) =
        Client::attach(&hub, &key('n'), &log, &[("FAKE_NOISY", "1")], PROTOCOL);
    assert!(initialized.unwrap().get("result").is_some());
    second.call(json!(0), "pid");
    first.call(json!(1), "pid");
    assert_eq!(second.recv().unwrap()["id"], 0);
    assert_eq!(first.recv().unwrap()["id"], 1);
    let report = hub.status();
    assert_eq!(report["upstreams"][0]["init"], "ready", "{report}");
    let counters = &report["counters"][&key('n')[..12]];
    assert!(counters["mcp_upstream_non_json_line"].as_u64().unwrap() >= 3);
    assert_eq!(counters["mcp_upstream_unmatched_response"], 1, "{counters}");
    assert_eq!(counters["errors"], 0, "{counters}");
    assert_eq!(read_log(&log).matches("started ").count(), 1);
    // Several noise lines, at most one event, and never their text.
    let events = std::fs::read_to_string(hub.root.join("events.jsonl")).unwrap();
    assert_eq!(
        events.matches("upstream_non_json_line").count(),
        1,
        "{events}"
    );
    assert!(!events.contains("invalid_grant"), "{events}");
    assert!(!events.contains("noise before"), "{events}");
}
