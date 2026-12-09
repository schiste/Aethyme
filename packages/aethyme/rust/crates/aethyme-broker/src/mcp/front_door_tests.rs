//! Tests for the front door: auth, routing, session isolation, the HTTP
//! proxy and the token file. Upstreams are in-process fakes: no real hub,
//! launchd, browser or network beyond loopback.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::front_door::{
    FrontDoor, FrontDoorConfig, HttpUpstream, ServerLaunch, StdioChannel, StdioConnector,
    StopHandle, TokenStore, TrustedServerResolver, UpstreamAddr, constant_time_eq,
};
use super::jsonrpc::read_message;

// ---------------------------------------------------------------------------
// Fakes

/// A stdio upstream: each `connect` is one hub client of one fake server
/// process, numbered so tests can tell sessions apart.
struct FakeConnector {
    attaches: AtomicUsize,
    refuse: Mutex<Option<String>>,
    /// Close the upstream after answering this many requests (0: never).
    crash_after: AtomicUsize,
}

impl FakeConnector {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            attaches: AtomicUsize::new(0),
            refuse: Mutex::new(None),
            crash_after: AtomicUsize::new(0),
        })
    }
}

impl StdioConnector for FakeConnector {
    fn connect(&self, initialize: &[u8]) -> Result<(StdioChannel, Vec<u8>), String> {
        if let Some(reason) = self.refuse.lock().unwrap().clone() {
            return Err(reason);
        }
        let number = self.attaches.fetch_add(1, Ordering::SeqCst) + 1;
        let crash_after = self.crash_after.load(Ordering::SeqCst);
        let (ours, theirs) = UnixStream::pair().unwrap();
        let init: Value = serde_json::from_slice(initialize).unwrap();
        let reply = json!({"jsonrpc": "2.0", "id": init["id"], "result": {"upstream": number}});
        let mut served = theirs.try_clone().unwrap();
        thread::spawn(move || {
            let mut reader = BufReader::new(theirs);
            let mut answered = 0;
            while let Ok(Some(line)) = read_message(&mut reader) {
                let message: Value = serde_json::from_slice(&line).unwrap();
                if message.get("id").is_none() {
                    continue;
                }
                let answer = json!({"jsonrpc": "2.0", "id": message["id"],
                    "result": {"upstream": number, "method": message["method"]}});
                if served.write_all(format!("{answer}\n").as_bytes()).is_err() {
                    return;
                }
                answered += 1;
                if crash_after != 0 && answered >= crash_after {
                    return;
                }
            }
        });
        Ok((
            StdioChannel {
                writer: Box::new(ours.try_clone().unwrap()),
                reader: Box::new(BufReader::new(ours)),
            },
            format!("{reply}").into_bytes(),
        ))
    }
}

/// What the fake HTTP server saw on its last request.
#[derive(Default, Clone)]
struct Seen {
    headers: HashMap<String, String>,
}

/// A fake streamable-HTTP MCP server on loopback, one session per
/// `initialize`.
struct FakeHttp {
    port: u16,
    bearer: Option<String>,
    starts: AtomicUsize,
    running: AtomicBool,
    stops: AtomicUsize,
    seen: Arc<Mutex<Seen>>,
}

impl FakeHttp {
    fn new(bearer: Option<&str>) -> Arc<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Seen::default()));
        let server_seen = Arc::clone(&seen);
        let sessions = Arc::new(AtomicUsize::new(0));
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                let seen = Arc::clone(&server_seen);
                let sessions = Arc::clone(&sessions);
                thread::spawn(move || serve_fake_http(stream, &seen, &sessions));
            }
        });
        Arc::new(Self {
            port,
            bearer: bearer.map(str::to_string),
            starts: AtomicUsize::new(0),
            running: AtomicBool::new(false),
            stops: AtomicUsize::new(0),
            seen,
        })
    }
}

fn serve_fake_http(mut stream: TcpStream, seen: &Mutex<Seen>, sessions: &AtomicUsize) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let method = line.split_whitespace().next().unwrap_or("").to_string();
    let mut headers = HashMap::new();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        let header = header.trim_end().to_string();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let length: usize = headers
        .get("content-length")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).unwrap();
    *seen.lock().unwrap() = Seen {
        headers: headers.clone(),
    };
    let (status, session, payload) = if method == "DELETE" {
        (200, None, String::new())
    } else {
        let message: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        match message.get("method").and_then(Value::as_str) {
            Some("initialize") => {
                let number = sessions.fetch_add(1, Ordering::SeqCst) + 1;
                let id = format!("fake-session-{number}");
                (
                    200,
                    Some(id.clone()),
                    json!({"jsonrpc": "2.0", "id": message["id"], "result": {"session": id}})
                        .to_string(),
                )
            }
            Some(method) if message.get("id").is_some() => {
                let session = headers.get("mcp-session-id").cloned().unwrap_or_default();
                (
                    200,
                    None,
                    json!({"jsonrpc": "2.0", "id": message["id"],
                        "result": {"session": session, "method": method}})
                    .to_string(),
                )
            }
            _ => (202, None, String::new()),
        }
    };
    let mut head =
        format!("HTTP/1.1 {status} X\r\nConnection: close\r\nContent-Type: application/json\r\n");
    if let Some(session) = session {
        head.push_str(&format!("Mcp-Session-Id: {session}\r\n"));
    }
    head.push_str(&format!(
        "Content-Length: {}\r\n\r\n{payload}",
        payload.len()
    ));
    // The client may already be gone.
    drop(stream.write_all(head.as_bytes()));
}

impl HttpUpstream for FakeHttp {
    fn ensure_running(&self) -> Result<UpstreamAddr, String> {
        if !self.running.swap(true, Ordering::SeqCst) {
            self.starts.fetch_add(1, Ordering::SeqCst);
        }
        Ok(UpstreamAddr {
            port: self.port,
            path: "/mcp".into(),
            bearer: self.bearer.clone(),
        })
    }

    fn stop(&self) {
        if self.running.swap(false, Ordering::SeqCst) {
            self.stops.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    fn authenticated(&self) -> bool {
        self.bearer.is_some()
    }
}

/// The trusted set of a test, with a count of how often it was asked.
struct StubResolver {
    servers: Mutex<HashMap<String, ServerLaunch>>,
    resolves: AtomicUsize,
}

impl StubResolver {
    fn new(servers: Vec<(&str, ServerLaunch)>) -> Arc<Self> {
        Arc::new(Self {
            servers: Mutex::new(
                servers
                    .into_iter()
                    .map(|(name, launch)| (name.to_string(), launch))
                    .collect(),
            ),
            resolves: AtomicUsize::new(0),
        })
    }
}

impl TrustedServerResolver for StubResolver {
    fn names(&self) -> Vec<String> {
        self.servers.lock().unwrap().keys().cloned().collect()
    }

    fn resolve(&self, name: &str) -> Result<Option<ServerLaunch>, String> {
        self.resolves.fetch_add(1, Ordering::SeqCst);
        Ok(self.servers.lock().unwrap().get(name).cloned())
    }
}

// ---------------------------------------------------------------------------
// Harness

struct Door {
    port: u16,
    token: String,
    stop: StopHandle,
    thread: Option<thread::JoinHandle<()>>,
    directory: tempfile::TempDir,
}

impl Door {
    fn start(resolver: Arc<dyn TrustedServerResolver>) -> Self {
        Self::start_with(resolver, |_| {})
    }

    fn start_with(
        resolver: Arc<dyn TrustedServerResolver>,
        tune: impl FnOnce(&mut FrontDoorConfig),
    ) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = TokenStore::new(directory.path());
        let token = store.load_or_create().unwrap();
        let mut config = FrontDoorConfig::new(0, store, Some(directory.path().to_path_buf()));
        tune(&mut config);
        let door = FrontDoor::bind(config, resolver).unwrap();
        let port = door.local_addr().unwrap().port();
        let stop = door.stop_handle().unwrap();
        let thread = thread::spawn(move || door.serve().unwrap());
        Self {
            port,
            token,
            stop,
            thread: Some(thread),
            directory,
        }
    }

    fn call(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Reply {
        raw(self.port, method, path, headers, body)
    }

    /// An authorised request.
    fn auth(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Reply {
        let bearer = format!("Bearer {}", self.token);
        let mut all = vec![("Authorization", bearer.as_str())];
        all.extend_from_slice(headers);
        raw(self.port, method, path, &all, body)
    }

    fn post(&self, path: &str, session: Option<&str>, body: &Value) -> Reply {
        let mut headers = vec![("Content-Type", "application/json")];
        if let Some(session) = session {
            headers.push(("Mcp-Session-Id", session));
        }
        self.auth("POST", path, &headers, &body.to_string())
    }

    fn initialize(&self, path: &str) -> (String, Value) {
        let reply = self.post(
            path,
            None,
            &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
        );
        assert_eq!(reply.status, 200, "{}", reply.body);
        let session = reply
            .header("mcp-session-id")
            .expect("a session id")
            .to_string();
        (session, serde_json::from_str(&reply.body).unwrap())
    }

    fn status(&self) -> Value {
        let reply = self.auth("GET", "/front-door/status", &[], "");
        assert_eq!(reply.status, 200);
        serde_json::from_str(&reply.body).unwrap()
    }

    fn token_store(&self) -> TokenStore {
        TokenStore::new(self.directory.path())
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.stop.stop();
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

fn raw(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Reply {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut request = format!("{method} {path} HTTP/1.1\r\n");
    if !headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("host"))
    {
        request.push_str(&format!("Host: 127.0.0.1:{port}\r\n"));
    }
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
    stream.write_all(request.as_bytes()).unwrap();
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).unwrap();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let mut lines = head.lines();
    let status = lines
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_string(), value.trim().to_string()))
        .collect();
    Reply {
        status,
        headers,
        body: body.to_string(),
    }
}

fn stdio_door(connector: &Arc<FakeConnector>) -> Door {
    let launch = ServerLaunch::Stdio(Arc::clone(connector) as Arc<dyn StdioConnector>);
    Door::start(StubResolver::new(vec![("mordor-staging", launch)]))
}

fn http_door(upstream: &Arc<FakeHttp>) -> Door {
    let launch = ServerLaunch::Http {
        identity: "v1".into(),
        upstream: Arc::clone(upstream) as Arc<dyn HttpUpstream>,
    };
    Door::start(StubResolver::new(vec![("playwright", launch)]))
}

fn initialize_body() -> String {
    json!({"jsonrpc": "2.0", "id": 1, "method": "initialize"}).to_string()
}

// ---------------------------------------------------------------------------
// Token and bind

#[test]
fn constant_time_comparison_is_exact() {
    assert!(constant_time_eq(b"abc", b"abc"));
    assert!(!constant_time_eq(b"abc", b"abd"));
    assert!(!constant_time_eq(b"abc", b"abcd"));
    assert!(!constant_time_eq(b"", b"a"));
    assert!(constant_time_eq(b"", b""));
}

#[test]
fn the_token_file_is_private_stable_and_rotates() {
    let directory = tempfile::tempdir().unwrap();
    let store = TokenStore::new(&directory.path().join("mcp"));
    let first = store.load_or_create().unwrap();
    assert_eq!(first.len(), 64);
    let mode = std::fs::metadata(store.path())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    assert_eq!(
        store.load_or_create().unwrap(),
        first,
        "load never replaces"
    );
    let second = store.rotate().unwrap();
    assert_ne!(second, first);
    assert_eq!(store.read().unwrap(), second);
    let mode = std::fs::metadata(store.path())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "rotation keeps the file private");
}

#[test]
fn a_token_file_that_is_loose_malformed_or_a_symlink_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let store = TokenStore::new(directory.path());
    store.load_or_create().unwrap();
    std::fs::set_permissions(store.path(), std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        store.read().unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert!(
        store.load_or_create().is_err(),
        "a loose file is not replaced silently"
    );
    std::fs::write(store.path(), "not hex\n").unwrap();
    std::fs::set_permissions(store.path(), std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        store.read().unwrap_err().kind(),
        std::io::ErrorKind::InvalidData
    );
    std::fs::remove_file(store.path()).unwrap();
    let target = directory.path().join("elsewhere");
    std::fs::write(&target, "a".repeat(64)).unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::os::unix::fs::symlink(&target, store.path()).unwrap();
    assert!(store.read().is_err(), "a symlinked token file is refused");
}

#[test]
fn a_non_loopback_bind_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    for address in [
        IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)),
    ] {
        let mut config = FrontDoorConfig::new(0, TokenStore::new(directory.path()), None);
        config.address = address;
        let error = FrontDoor::bind(config, StubResolver::new(vec![]))
            .err()
            .expect("refused");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{address}");
    }
}

// ---------------------------------------------------------------------------
// Auth

#[test]
fn requests_without_or_with_a_wrong_token_get_401_and_nothing_runs() {
    let connector = FakeConnector::new();
    let door = stdio_door(&connector);
    let body = initialize_body();
    let path = "/mcp/mordor-staging";
    let none = door.call("POST", path, &[], &body);
    assert_eq!(none.status, 401);
    assert_eq!(none.header("www-authenticate"), Some("Bearer"));
    let zeros = format!("Bearer {}", "0".repeat(64));
    assert_eq!(
        door.call("POST", path, &[("Authorization", &zeros)], &body)
            .status,
        401
    );
    let basic = format!("Basic {}", door.token);
    assert_eq!(
        door.call("POST", path, &[("Authorization", &basic)], &body)
            .status,
        401
    );
    let near = format!("Bearer {}", &door.token[..63]);
    assert_eq!(
        door.call("POST", path, &[("Authorization", &near)], &body)
            .status,
        401
    );
    let good = format!("Bearer {}", door.token);
    let twice = door.call(
        "POST",
        path,
        &[("Authorization", &good), ("Authorization", "Bearer x")],
        &body,
    );
    assert_eq!(twice.status, 401, "two Authorization headers are ambiguous");
    assert_eq!(
        connector.attaches.load(Ordering::SeqCst),
        0,
        "no upstream was touched"
    );
    assert_eq!(door.status()["counters"]["auth_refused"], 5);
}

#[test]
fn the_token_scheme_is_case_insensitive_and_rotation_applies_at_once() {
    let connector = FakeConnector::new();
    let door = stdio_door(&connector);
    let body = initialize_body();
    let path = "/mcp/mordor-staging";
    let lower = format!("bearer {}", door.token);
    assert_eq!(
        door.call("POST", path, &[("Authorization", &lower)], &body)
            .status,
        200
    );
    let old = format!("Bearer {}", door.token);
    door.token_store().rotate().unwrap();
    assert_eq!(
        door.call("POST", path, &[("Authorization", &old)], &body)
            .status,
        401,
        "the old token stops working without a restart"
    );
    let fresh = format!("Bearer {}", door.token_store().read().unwrap());
    assert_eq!(
        door.call("POST", path, &[("Authorization", &fresh)], &body)
            .status,
        200
    );
}

#[test]
fn a_loose_token_file_fails_closed_for_everyone() {
    let connector = FakeConnector::new();
    let door = stdio_door(&connector);
    std::fs::set_permissions(
        door.token_store().path(),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let reply = door.auth("POST", "/mcp/mordor-staging", &[], &initialize_body());
    assert_eq!(
        reply.status, 503,
        "the right token is still refused while the file is loose"
    );
    assert_eq!(connector.attaches.load(Ordering::SeqCst), 0);
}

#[test]
fn an_origin_header_or_a_foreign_host_is_refused_even_with_the_token() {
    let connector = FakeConnector::new();
    let door = stdio_door(&connector);
    let body = initialize_body();
    let path = "/mcp/mordor-staging";
    let origin = door.auth("POST", path, &[("Origin", "http://evil.example")], &body);
    assert_eq!(origin.status, 403);
    let rebinding = door.auth("POST", path, &[("Host", "evil.example:80")], &body);
    assert_eq!(rebinding.status, 403);
    let wrong_port = door.auth("POST", path, &[("Host", "127.0.0.1:1")], &body);
    assert_eq!(wrong_port.status, 403);
    let localhost = format!("localhost:{}", door.port);
    let same = door.auth("POST", path, &[("Host", &localhost)], &body);
    assert_eq!(same.status, 200, "localhost is the same endpoint");
    assert_eq!(connector.attaches.load(Ordering::SeqCst), 1);
}

#[test]
fn unknown_servers_are_404_after_auth_and_oddly_named_ones_never_resolve() {
    let resolver = StubResolver::new(vec![]);
    let door = Door::start(Arc::clone(&resolver) as Arc<dyn TrustedServerResolver>);
    let body = "{}";
    assert_eq!(
        door.call("POST", "/mcp/nope", &[], body).status,
        401,
        "no existence oracle without a token"
    );
    assert_eq!(door.auth("POST", "/mcp/nope", &[], body).status, 404);
    for path in ["/mcp/", "/mcp/a/b", "/mcp/../etc", "/mcp/a%2Fb", "/other"] {
        assert_eq!(door.auth("POST", path, &[], body).status, 404, "{path}");
    }
    assert_eq!(
        resolver.resolves.load(Ordering::SeqCst),
        1,
        "only the well-formed name 'nope' reached the resolver"
    );
}

#[test]
fn a_client_cannot_supply_a_command_only_a_name() {
    // The resolver's signature takes a name and nothing else, and the
    // request body is never inspected for argv, cwd or environment.
    let connector = FakeConnector::new();
    let door = stdio_door(&connector);
    let reply = door.post(
        "/mcp/mordor-staging",
        None,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"argv": ["/bin/sh", "-c", "touch /tmp/pwned"], "command": "x"}}),
    );
    assert_eq!(reply.status, 200);
    assert_eq!(connector.attaches.load(Ordering::SeqCst), 1);
}

#[test]
fn the_status_endpoint_needs_the_token_and_lists_servers() {
    let connector = FakeConnector::new();
    let door = stdio_door(&connector);
    assert_eq!(door.call("GET", "/front-door/status", &[], "").status, 401);
    let status = door.status();
    assert_eq!(status["schema"], "aethyme.mcp-front-door-status/v1");
    assert_eq!(status["servers"][0]["name"], "mordor-staging");
}

// ---------------------------------------------------------------------------
// Stdio sessions

#[test]
fn each_http_session_is_its_own_upstream_client() {
    let connector = FakeConnector::new();
    let door = stdio_door(&connector);
    let path = "/mcp/mordor-staging";
    let (first, first_init) = door.initialize(path);
    let (second, second_init) = door.initialize(path);
    assert_ne!(first, second);
    assert_eq!(first_init["result"]["upstream"], 1);
    assert_eq!(second_init["result"]["upstream"], 2);
    assert_eq!(first.len(), 32);
    let list = json!({"jsonrpc": "2.0", "id": 7, "method": "tools/list"});
    let a: Value = serde_json::from_str(&door.post(path, Some(&first), &list).body).unwrap();
    let b: Value = serde_json::from_str(&door.post(path, Some(&second), &list).body).unwrap();
    assert_eq!(
        a["result"]["upstream"], 1,
        "the same id on two sessions never crosses"
    );
    assert_eq!(b["result"]["upstream"], 2);
    assert_eq!(a["id"], 7);
    assert_eq!(door.status()["sessions"], 2);
}

#[test]
fn a_notification_is_accepted_and_get_has_no_stream() {
    let connector = FakeConnector::new();
    let door = stdio_door(&connector);
    let path = "/mcp/mordor-staging";
    let (session, _) = door.initialize(path);
    let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    assert_eq!(door.post(path, Some(&session), &note).status, 202);
    let stream = door.auth("GET", path, &[("Mcp-Session-Id", &session)], "");
    assert_eq!(stream.status, 405);
}

#[test]
fn a_session_id_works_only_on_its_own_server_and_only_when_present() {
    let connector = FakeConnector::new();
    let other = FakeConnector::new();
    let door = Door::start(StubResolver::new(vec![
        (
            "one",
            ServerLaunch::Stdio(Arc::clone(&connector) as Arc<dyn StdioConnector>),
        ),
        (
            "two",
            ServerLaunch::Stdio(Arc::clone(&other) as Arc<dyn StdioConnector>),
        ),
    ]));
    let (session, _) = door.initialize("/mcp/one");
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    assert_eq!(
        door.post("/mcp/two", Some(&session), &request).status,
        404,
        "another server's path"
    );
    assert_eq!(
        door.post("/mcp/one", Some("deadbeef"), &request).status,
        404,
        "a made-up id"
    );
    assert_eq!(
        door.post("/mcp/one", None, &request).status,
        400,
        "no id and not initialize"
    );
    assert_eq!(door.post("/mcp/one", Some(&session), &request).status, 200);
}

#[test]
fn delete_ends_a_session_and_later_requests_get_404() {
    let connector = FakeConnector::new();
    let door = stdio_door(&connector);
    let path = "/mcp/mordor-staging";
    let (session, _) = door.initialize(path);
    assert_eq!(
        door.auth("DELETE", path, &[("Mcp-Session-Id", &session)], "")
            .status,
        204
    );
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    assert_eq!(door.post(path, Some(&session), &request).status, 404);
    assert_eq!(door.status()["sessions"], 0);
}

#[test]
fn a_server_that_cannot_be_shared_is_503_with_the_reason() {
    let connector = FakeConnector::new();
    *connector.refuse.lock().unwrap() = Some("unhealthy:crash_loop".into());
    let door = stdio_door(&connector);
    let reply = door.post(
        "/mcp/mordor-staging",
        None,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize"}),
    );
    assert_eq!(reply.status, 503);
    assert!(
        reply.body.contains("unhealthy:crash_loop"),
        "{}",
        reply.body
    );
    assert_eq!(door.status()["sessions"], 0);
}

#[test]
fn a_lost_upstream_ends_the_session_so_the_client_reinitializes() {
    let connector = FakeConnector::new();
    connector.crash_after.store(1, Ordering::SeqCst);
    let door = stdio_door(&connector);
    let path = "/mcp/mordor-staging";
    let (session, _) = door.initialize(path);
    let first = door.post(
        path,
        Some(&session),
        &json!({"jsonrpc": "2.0", "id": 5, "method": "a"}),
    );
    assert_eq!(first.status, 200, "the answered request completes");
    // The fake closes its side right after that answer.
    thread::sleep(Duration::from_millis(200));
    let second = door.post(
        path,
        Some(&session),
        &json!({"jsonrpc": "2.0", "id": 6, "method": "b"}),
    );
    let value: Value = serde_json::from_str(&second.body).unwrap_or(Value::Null);
    assert!(
        second.status == 404 || value["error"]["data"]["retryable"] == true,
        "a lost session is retryable or gone: {} {}",
        second.status,
        second.body
    );
    let third = door.post(
        path,
        Some(&session),
        &json!({"jsonrpc": "2.0", "id": 7, "method": "c"}),
    );
    assert_eq!(third.status, 404);
    let (_, fresh) = door.initialize(path);
    assert!(
        fresh["result"]["upstream"].as_u64().unwrap() >= 2,
        "a new session attaches again"
    );
}

#[test]
fn concurrent_clients_keep_their_own_sessions() {
    let connector = FakeConnector::new();
    let door = Arc::new(stdio_door(&connector));
    let mut workers = Vec::new();
    for _ in 0..8 {
        let door = Arc::clone(&door);
        workers.push(thread::spawn(move || {
            let path = "/mcp/mordor-staging";
            let (session, init) = door.initialize(path);
            let mine = init["result"]["upstream"].as_u64().unwrap();
            for id in 0..10 {
                let request = json!({"jsonrpc": "2.0", "id": id, "method": "m"});
                let reply = door.post(path, Some(&session), &request);
                let value: Value = serde_json::from_str(&reply.body).unwrap();
                assert_eq!(value["result"]["upstream"].as_u64().unwrap(), mine);
                assert_eq!(value["id"], id);
            }
            mine
        }));
    }
    let mut seen: Vec<u64> = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .collect();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), 8, "eight clients, eight upstream attachments");
}

#[test]
fn the_resolver_is_asked_once_per_ttl_not_per_request() {
    let connector = FakeConnector::new();
    let resolver = StubResolver::new(vec![(
        "mordor-staging",
        ServerLaunch::Stdio(Arc::clone(&connector) as Arc<dyn StdioConnector>),
    )]);
    let door = Door::start(Arc::clone(&resolver) as Arc<dyn TrustedServerResolver>);
    let path = "/mcp/mordor-staging";
    let (session, _) = door.initialize(path);
    for id in 0..5 {
        let request = json!({"jsonrpc": "2.0", "id": id, "method": "m"});
        door.post(path, Some(&session), &request);
    }
    assert_eq!(resolver.resolves.load(Ordering::SeqCst), 1);
}

// ---------------------------------------------------------------------------
// HTTP proxy

#[test]
fn the_proxy_passes_sessions_through_and_never_forwards_the_clients_credentials() {
    let upstream = FakeHttp::new(None);
    let door = http_door(&upstream);
    let path = "/mcp/playwright";
    let (a, init) = door.initialize(path);
    let (b, _) = door.initialize(path);
    assert_eq!(a, "fake-session-1");
    assert_eq!(
        b, "fake-session-2",
        "each HTTP session is its own upstream session"
    );
    assert_eq!(init["result"]["session"], "fake-session-1");
    let reply = door.auth(
        "POST",
        path,
        &[
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", &b),
            ("Cookie", "secret=1"),
        ],
        &json!({"jsonrpc": "2.0", "id": 3, "method": "browser_navigate"}).to_string(),
    );
    let value: Value = serde_json::from_str(&reply.body).unwrap();
    assert_eq!(value["result"]["session"], "fake-session-2");
    let seen = upstream.seen.lock().unwrap().clone();
    assert!(
        !seen.headers.contains_key("authorization"),
        "the host token never reaches the upstream"
    );
    assert!(!seen.headers.contains_key("cookie"));
    assert!(!seen.headers.contains_key("origin"));
    assert_eq!(
        seen.headers.get("mcp-session-id").map(String::as_str),
        Some("fake-session-2")
    );
    assert_eq!(
        upstream.starts.load(Ordering::SeqCst),
        1,
        "started once, on the first request"
    );
}

#[test]
fn the_proxy_sends_the_upstreams_own_bearer_when_it_has_one() {
    let upstream = FakeHttp::new(Some("upstream-secret"));
    let door = http_door(&upstream);
    door.initialize("/mcp/playwright");
    let seen = upstream.seen.lock().unwrap().clone();
    assert_eq!(
        seen.headers.get("authorization").map(String::as_str),
        Some("Bearer upstream-secret")
    );
    assert_eq!(door.status()["servers"][0]["upstream_authenticated"], true);
}

#[test]
fn an_upstream_without_its_own_auth_is_reported_as_such() {
    let upstream = FakeHttp::new(None);
    let door = http_door(&upstream);
    door.initialize("/mcp/playwright");
    let status = door.status();
    assert_eq!(status["servers"][0]["kind"], "http");
    assert_eq!(status["servers"][0]["upstream_authenticated"], false);
    assert_eq!(status["servers"][0]["upstream_running"], true);
}

#[test]
fn an_idle_http_upstream_is_stopped_and_started_again_on_demand() {
    let upstream = FakeHttp::new(None);
    let launch = ServerLaunch::Http {
        identity: "v1".into(),
        upstream: Arc::clone(&upstream) as Arc<dyn HttpUpstream>,
    };
    let door = Door::start_with(StubResolver::new(vec![("playwright", launch)]), |config| {
        config.upstream_idle = Duration::from_millis(100);
        config.reap_every = Duration::from_millis(50);
    });
    door.initialize("/mcp/playwright");
    assert!(upstream.running());
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while upstream.running() && std::time::Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
    }
    assert!(!upstream.running(), "stopped after the idle period");
    assert_eq!(upstream.stops.load(Ordering::SeqCst), 1);
    door.initialize("/mcp/playwright");
    assert_eq!(
        upstream.starts.load(Ordering::SeqCst),
        2,
        "the next request starts it again"
    );
}

#[test]
fn a_changed_server_identity_stops_the_old_upstream() {
    let old = FakeHttp::new(None);
    let new = FakeHttp::new(None);
    let resolver = StubResolver::new(vec![(
        "playwright",
        ServerLaunch::Http {
            identity: "v1".into(),
            upstream: Arc::clone(&old) as Arc<dyn HttpUpstream>,
        },
    )]);
    let door = Door::start_with(
        Arc::clone(&resolver) as Arc<dyn TrustedServerResolver>,
        |config| config.resolve_ttl = Duration::from_millis(50),
    );
    door.initialize("/mcp/playwright");
    assert!(old.running());
    resolver.servers.lock().unwrap().insert(
        "playwright".into(),
        ServerLaunch::Http {
            identity: "v2".into(),
            upstream: Arc::clone(&new) as Arc<dyn HttpUpstream>,
        },
    );
    thread::sleep(Duration::from_millis(150));
    door.initialize("/mcp/playwright");
    assert!(
        !old.running(),
        "the old configuration's upstream was stopped"
    );
    assert!(new.running());
}

#[test]
fn shutdown_stops_every_http_upstream_it_started() {
    let upstream = FakeHttp::new(None);
    let door = http_door(&upstream);
    door.initialize("/mcp/playwright");
    assert!(upstream.running());
    drop(door);
    assert!(!upstream.running());
}
