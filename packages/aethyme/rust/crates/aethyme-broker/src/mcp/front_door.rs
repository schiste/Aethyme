//! The MCP front door: one fixed loopback HTTP endpoint (streamable HTTP) in
//! front of every shared MCP server, so agents use a plain URL entry and no
//! per-agent bridge process stays alive.
//!
//! ```text
//! agent --HTTP, Authorization: Bearer <host token>--> /mcp/<server>
//!   stdio upstream (the hub's multiplexer):  one HTTP session = one hub client
//!   HTTP upstream (a browser server):        proxied; one upstream session per
//!                                            HTTP session, on a port only the
//!                                            front door knows
//! ```
//!
//! Security, in the order a request meets it:
//! - **Loopback only.** [`FrontDoor::bind`] refuses any address that is not a
//!   loopback address.
//! - **`Host` and `Origin`.** A request whose `Host` is not this endpoint
//!   (DNS rebinding) or that carries an `Origin` header (a browser page) is
//!   refused before anything else.
//! - **A per-user bearer token**, read from [`TOKEN_FILE`] under the host
//!   state directory on every request (so a rotation applies at once). The
//!   file must be a regular file, owned by this user, mode `0600`, holding 64
//!   hex digits, or every request is refused. The comparison is constant
//!   time ([`constant_time_eq`]). A missing or wrong token gets 401 and
//!   counts as `mcp_front_door_auth_refused`.
//! - **A trusted server set.** The server a path names is looked up through a
//!   [`TrustedServerResolver`]; a client never supplies a command, argument
//!   or environment. An unknown name is 404 and nothing runs.
//!
//! Sessions: for a stdio upstream the front door issues its own
//! `Mcp-Session-Id` (128 random bits) at `initialize` and keeps the hub
//! connection that session owns; a session id works only on the path it was
//! made for. For an HTTP upstream the upstream's own session ids pass
//! through, so each HTTP session is its own upstream session (with a
//! `--isolated` Playwright that is one `BrowserContext` per session). A
//! `GET` event stream is offered for HTTP upstreams that offer one; stdio
//! upstreams answer 405 (no server-initiated stream), as the hub's
//! multiplexer never forwards a request meant for one agent to another.
//!
//! The upstream process of an HTTP server is started on the first request,
//! on an ephemeral loopback port that only the front door passes on, and
//! stopped after [`FrontDoorConfig::upstream_idle`] without a request. A
//! server with no authentication option of its own (Playwright) listens on
//! that port without a token: the port is not advertised, is owned by the
//! front door's process group (checked), and is reachable only by a local
//! process that scans loopback ports. `front-door status` reports such a
//! server as `upstream_authenticated: false`.
//!
//! Telemetry: per-request spans `mcp_front_door_route` and
//! `mcp_front_door_resolve` (recorded when a command runs the door in
//! process), and lines in `<host state>/mcp/events.jsonl` (`command =
//! "front-door"`) for session opens and refusals, upstream starts, failures
//! and stops, with per-phase milliseconds. Counters are in `front-door
//! status`. No request body, header value, path or token is recorded.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::http::{self, DEFAULT_PATH, Target};
use super::jsonrpc::{self, Kind, MAX_MESSAGE_BYTES, read_message};
use super::open_files;
use super::telemetry::{self, Event};

/// The port the front door listens on unless told otherwise.
pub const DEFAULT_PORT: u16 = 47290;
/// The token file, under `<host state>/mcp/`.
pub const TOKEN_FILE: &str = "front-door.token";
/// Written by a running front door: its pid and port.
pub const STATE_FILE: &str = "front-door.json";
/// The variable the generated agent entries read the token from.
pub const TOKEN_ENV: &str = "AETHYME_MCP_TOKEN";
/// The authenticated status endpoint.
pub const STATUS_PATH: &str = "/front-door/status";
pub const STATUS_SCHEMA: &str = "aethyme.mcp-front-door-status/v1";
/// Path prefix of the per-server endpoints.
pub const MCP_PREFIX: &str = "/mcp/";

const TOKEN_HEX_LEN: usize = 64;
const MAX_HEAD_BYTES: usize = 64 * 1024;
const MAX_HEADERS: usize = 100;
const MAX_CONNECTIONS: usize = 128;
const MAX_SESSIONS: usize = 256;
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);
const EVENT_THROTTLE: Duration = Duration::from_secs(10);
const SERVER_NAME_MAX: usize = 64;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

// ---------------------------------------------------------------------------
// The token

/// Whether `a` and `b` are equal, in time that does not depend on where
/// they differ or on their lengths (both are hashed first).
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let left = Sha256::digest(a);
    let right = Sha256::digest(b);
    left.iter()
        .zip(right.iter())
        .fold(0u8, |difference, (x, y)| difference | (x ^ y))
        == 0
}

/// The host token file.
#[derive(Debug, Clone)]
pub struct TokenStore {
    path: PathBuf,
}

impl TokenStore {
    /// The token file inside `mcp_directory` (`<host state>/mcp`).
    pub fn new(mcp_directory: &Path) -> Self {
        Self {
            path: mcp_directory.join(TOKEN_FILE),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The token. A file that is not a regular file of this user, mode
    /// `0600`, holding exactly 64 hex digits is refused, never repaired.
    pub fn read(&self) -> io::Result<String> {
        let metadata = std::fs::symlink_metadata(&self.path)?;
        if !metadata.file_type().is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the front-door token is not a regular file",
            ));
        }
        if metadata.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the front-door token file is readable by others; run `aethyme mcp front-door token rotate`",
            ));
        }
        if metadata.uid() != crate::service::transport::owner() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the front-door token file belongs to another user",
            ));
        }
        let text = std::fs::read_to_string(&self.path)?;
        let token = text.trim();
        let valid = token.len() == TOKEN_HEX_LEN
            && token
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        if !valid {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the front-door token file does not hold 64 hex digits; run `aethyme mcp front-door token rotate`",
            ));
        }
        Ok(token.to_string())
    }

    /// The token, created when no file exists (never replacing one).
    pub fn load_or_create(&self) -> io::Result<String> {
        match self.read() {
            Ok(token) => return Ok(token),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        self.write_new(false)
    }

    /// Replace the token. Running front doors use the new one at once.
    pub fn rotate(&self) -> io::Result<String> {
        self.write_new(true)
    }

    fn write_new(&self, replace: bool) -> io::Result<String> {
        use std::os::unix::fs::DirBuilderExt;
        let directory = self
            .path
            .parent()
            .ok_or_else(|| io::Error::other("the token file has no directory"))?;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
        let token = http::new_token()?;
        let mut temporary = tempfile::Builder::new()
            .prefix(".front-door-token-")
            .tempfile_in(directory)?;
        temporary
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
        temporary.write_all(token.as_bytes())?;
        temporary.write_all(b"\n")?;
        temporary.as_file().sync_all()?;
        if replace {
            temporary.persist(&self.path).map_err(|error| error.error)?;
        } else {
            // Never overwrites: a racing creator's token wins.
            match temporary.persist_noclobber(&self.path) {
                Ok(_) => {}
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                    return self.read();
                }
                Err(error) => return Err(error.error),
            }
        }
        Ok(token)
    }
}

// ---------------------------------------------------------------------------
// What the door serves

/// Where an HTTP upstream answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpstreamAddr {
    pub port: u16,
    pub path: String,
    /// Sent as `Authorization: Bearer` to the upstream, when it has one.
    pub bearer: Option<String>,
}

/// An HTTP MCP server the front door proxies to.
pub trait HttpUpstream: Send + Sync {
    /// The upstream's address, starting it first when it is not running.
    fn ensure_running(&self) -> Result<UpstreamAddr, String>;
    /// Stop it (idle, replaced or shutting down).
    fn stop(&self);
    fn running(&self) -> bool;
    /// Whether the upstream checks a token of its own.
    fn authenticated(&self) -> bool;
}

/// What `initialize` returned from a stdio upstream's hub connection.
pub struct StdioChannel {
    pub writer: Box<dyn Write + Send>,
    pub reader: Box<dyn BufRead + Send>,
}

/// A stdio server reached through the hub's multiplexer.
pub trait StdioConnector: Send + Sync {
    /// Attach to the server, send the client's `initialize` line and return
    /// the channel plus the reply line. `Err(reason)`: the server cannot be
    /// shared right now (hub refused, fell back, no answer).
    fn connect(&self, initialize: &[u8]) -> Result<(StdioChannel, Vec<u8>), String>;

    /// What `status` reports: `stdio` (one upstream shared through the hub)
    /// or `stdio_process` (one process per front-door session).
    fn kind(&self) -> &'static str {
        "stdio"
    }
}

/// How one server is reached.
#[derive(Clone)]
pub enum ServerLaunch {
    Stdio(Arc<dyn StdioConnector>),
    Http {
        /// Changes when the server's configuration does; the front door then
        /// stops the old upstream and uses the new one.
        identity: String,
        upstream: Arc<dyn HttpUpstream>,
    },
}

/// The only source of what the front door may run. Implementations load
/// trusted configuration; nothing a client sends reaches them except the
/// server's name.
pub trait TrustedServerResolver: Send + Sync {
    /// The names this resolver serves.
    fn names(&self) -> Vec<String>;
    /// `Ok(None)`: no such server. `Err(reason)`: it exists but cannot be
    /// served (a refused entry, an unresolvable executable).
    fn resolve(&self, name: &str) -> Result<Option<ServerLaunch>, String>;
}

/// How the door runs.
#[derive(Debug, Clone)]
pub struct FrontDoorConfig {
    pub address: IpAddr,
    /// 0 picks a free port (tests).
    pub port: u16,
    pub tokens: TokenStore,
    /// `<host state>/mcp`, for `events.jsonl` and the state file.
    pub mcp_directory: Option<PathBuf>,
    /// An idle stdio session is closed after this long.
    pub session_idle: Duration,
    /// An HTTP upstream with no request is stopped after this long.
    pub upstream_idle: Duration,
    /// Exit after this long with no request and no session (`None`: never).
    pub idle_exit: Option<Duration>,
    /// How long a resolved server is reused before the resolver is asked
    /// again (a changed configuration applies after this).
    pub resolve_ttl: Duration,
    /// How often idle sessions and upstreams are looked for.
    pub reap_every: Duration,
}

impl FrontDoorConfig {
    pub fn new(port: u16, tokens: TokenStore, mcp_directory: Option<PathBuf>) -> Self {
        Self {
            address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port,
            tokens,
            mcp_directory,
            session_idle: Duration::from_secs(30 * 60),
            upstream_idle: Duration::from_secs(15 * 60),
            idle_exit: None,
            resolve_ttl: Duration::from_secs(10),
            reap_every: Duration::from_secs(15),
        }
    }
}

// ---------------------------------------------------------------------------
// State shared by the connection threads

#[derive(Default)]
struct Counters {
    requests: AtomicU64,
    auth_refused: AtomicU64,
    refused: AtomicU64,
    sessions_opened: AtomicU64,
    sessions_closed: AtomicU64,
    proxied: AtomicU64,
    upstream_errors: AtomicU64,
    /// Non-JSON lines an upstream wrote on stdout (ignored).
    mcp_upstream_non_json_line: AtomicU64,
    /// Upstream responses nobody waits for (dropped).
    mcp_upstream_unmatched_response: AtomicU64,
}

struct Launched {
    resolved_at: Instant,
    launch: Result<Option<ServerLaunch>, String>,
    last_used: Instant,
    in_flight: usize,
}

struct StdioSession {
    server: String,
    writer: Mutex<Box<dyn Write + Send>>,
    waiters: Mutex<HashMap<String, Sender<Vec<u8>>>>,
    last_used: Mutex<Instant>,
    closed: AtomicBool,
}

impl StdioSession {
    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        // Dropping the senders wakes every request still waiting.
        lock(&self.waiters).clear();
        // Dropping the writer ends what it owns: a per-session process is
        // stopped with it, a hub attachment is let go.
        *lock(&self.writer) = Box::new(io::sink());
    }
}

struct Shared {
    config: FrontDoorConfig,
    port: u16,
    resolver: Arc<dyn TrustedServerResolver>,
    launches: Mutex<HashMap<String, Launched>>,
    sessions: Mutex<HashMap<String, Arc<StdioSession>>>,
    counters: Counters,
    stop: AtomicBool,
    stop_signal: Mutex<Option<Sender<()>>>,
    connections: AtomicUsize,
    started: Instant,
    last_request: Mutex<Instant>,
    throttle: Mutex<HashMap<String, Instant>>,
}

impl Shared {
    fn event(
        &self,
        name: &str,
        outcome: &str,
        reason: Option<&str>,
        phases: BTreeMap<String, u64>,
        throttled: bool,
    ) {
        let Some(directory) = &self.config.mcp_directory else {
            return;
        };
        if throttled {
            let key = format!("{name}:{outcome}:{}", reason.unwrap_or_default());
            let mut last = lock(&self.throttle);
            let now = Instant::now();
            if last
                .get(&key)
                .is_some_and(|at| now.duration_since(*at) < EVENT_THROTTLE)
            {
                return;
            }
            // Only entries still inside the window can throttle anything.
            last.retain(|_, at| now.duration_since(*at) < EVENT_THROTTLE);
            last.insert(key, now);
        }
        let event = Event {
            at_ms: telemetry::now_ms(),
            command: "front-door".into(),
            name: name.to_string(),
            outcome: outcome.to_string(),
            reason: reason.map(str::to_string),
            copy: None,
            key: None,
            phases_ms: phases,
            shadowed: false,
            fallback: false,
            warnings: Vec::new(),
        };
        crate::warn_unrecorded(
            "record a front-door event",
            telemetry::append(directory, &event),
        );
    }

    /// The resolved launch for `name`, cached for [`FrontDoorConfig::resolve_ttl`]. A changed
    /// identity stops the previous HTTP upstream.
    fn launch(&self, name: &str) -> Result<Option<ServerLaunch>, String> {
        {
            let mut launches = lock(&self.launches);
            if let Some(entry) = launches.get_mut(name)
                && entry.resolved_at.elapsed() < self.config.resolve_ttl
            {
                entry.last_used = Instant::now();
                return entry.launch.clone();
            }
        }
        let _span = crate::phase_telemetry::span("mcp_front_door_resolve");
        let resolved = self.resolver.resolve(name);
        let identity = match &resolved {
            Ok(Some(ServerLaunch::Http { identity, .. })) => Some(identity.clone()),
            _ => None,
        };
        let mut launch = resolved;
        let mut in_flight = 0;
        let mut replaced: Option<Arc<dyn HttpUpstream>> = None;
        {
            let mut launches = lock(&self.launches);
            if let Some(old) = launches.remove(name) {
                in_flight = old.in_flight;
                if let Ok(Some(ServerLaunch::Http {
                    identity: old_identity,
                    upstream: old_upstream,
                })) = old.launch
                {
                    if identity.as_deref() == Some(old_identity.as_str()) {
                        // Same configuration: keep the running upstream.
                        launch = Ok(Some(ServerLaunch::Http {
                            identity: old_identity,
                            upstream: old_upstream,
                        }));
                    } else {
                        replaced = Some(old_upstream);
                    }
                }
            }
            launches.insert(
                name.to_string(),
                Launched {
                    resolved_at: Instant::now(),
                    launch: launch.clone(),
                    last_used: Instant::now(),
                    in_flight,
                },
            );
        }
        // Stopping can take seconds: never under the lock.
        if let Some(old) = replaced {
            old.stop();
        }
        launch
    }

    fn track(&self, name: &str, delta: isize) {
        if let Some(entry) = lock(&self.launches).get_mut(name) {
            entry.in_flight = entry.in_flight.saturating_add_signed(delta);
            entry.last_used = Instant::now();
        }
    }

    fn drop_session(&self, id: &str) {
        if let Some(session) = lock(&self.sessions).remove(id) {
            session.close();
            self.counters
                .sessions_closed
                .fetch_add(1, Ordering::Relaxed);
        }
    }

    fn stop_everything(&self) {
        let sessions: Vec<_> = lock(&self.sessions).drain().collect();
        for (_, session) in sessions {
            session.close();
        }
        let _span = crate::phase_telemetry::span("mcp_front_door_upstream_stop");
        for entry in lock(&self.launches).values() {
            if let Ok(Some(ServerLaunch::Http { upstream, .. })) = &entry.launch {
                upstream.stop();
            }
        }
    }

    fn request_stop(&self, address: SocketAddr) {
        self.stop.store(true, Ordering::Release);
        if let Some(sender) = lock(&self.stop_signal).as_ref() {
            // The reaper may already be gone.
            if sender.send(()).is_err() {
                return;
            }
        }
        // Wake the accept loop.
        if TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_err() {
            eprintln!("aethyme mcp front-door: could not wake the listener to stop");
        }
    }
}

/// Stops a running door from another thread.
#[derive(Clone)]
pub struct StopHandle {
    shared: Arc<Shared>,
    address: SocketAddr,
}

impl StopHandle {
    pub fn stop(&self) {
        self.shared.request_stop(self.address);
    }
}

/// A bound front door.
pub struct FrontDoor {
    listener: TcpListener,
    shared: Arc<Shared>,
}

impl FrontDoor {
    /// Bind the listener. Anything but a loopback address is refused.
    pub fn bind(
        config: FrontDoorConfig,
        resolver: Arc<dyn TrustedServerResolver>,
    ) -> io::Result<Self> {
        if !config.address.is_loopback() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "the MCP front door binds loopback addresses only, not {}",
                    config.address
                ),
            ));
        }
        let listener = TcpListener::bind(SocketAddr::new(config.address, config.port))?;
        let port = listener.local_addr()?.port();
        let shared = Arc::new(Shared {
            config,
            port,
            resolver,
            launches: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            counters: Counters::default(),
            stop: AtomicBool::new(false),
            stop_signal: Mutex::new(None),
            connections: AtomicUsize::new(0),
            started: Instant::now(),
            last_request: Mutex::new(Instant::now()),
            throttle: Mutex::new(HashMap::new()),
        });
        Ok(Self { listener, shared })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub fn stop_handle(&self) -> io::Result<StopHandle> {
        Ok(StopHandle {
            shared: Arc::clone(&self.shared),
            address: self.listener.local_addr()?,
        })
    }

    /// Accept connections until stopped, then close every session and stop
    /// every upstream the door started.
    pub fn serve(self) -> io::Result<()> {
        let address = self.listener.local_addr()?;
        let (stop_sender, stop_receiver) = channel::<()>();
        *lock(&self.shared.stop_signal) = Some(stop_sender);
        let reaper_shared = Arc::clone(&self.shared);
        let reaper = thread::Builder::new()
            .name("mcp-front-door-reaper".into())
            .spawn(move || reap_loop(&reaper_shared, &stop_receiver, address))?;
        for stream in self.listener.incoming() {
            if self.shared.stop.load(Ordering::Acquire) {
                break;
            }
            let Ok(stream) = stream else {
                self.shared
                    .event("-", "accept_failed", None, BTreeMap::new(), true);
                thread::sleep(open_files::ACCEPT_RETRY);
                continue;
            };
            if self.shared.connections.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
                self.shared.connections.fetch_sub(1, Ordering::AcqRel);
                self.shared.counters.refused.fetch_add(1, Ordering::Relaxed);
                refuse_busy(stream);
                continue;
            }
            let shared = Arc::clone(&self.shared);
            let spawned = thread::Builder::new()
                .name("mcp-front-door-conn".into())
                .spawn(move || {
                    handle_connection(&shared, stream);
                    shared.connections.fetch_sub(1, Ordering::AcqRel);
                });
            if let Err(error) = spawned {
                self.shared.connections.fetch_sub(1, Ordering::AcqRel);
                eprintln!("aethyme mcp front-door: could not start a connection thread: {error}");
            }
        }
        self.shared.request_stop(address);
        if reaper.join().is_err() {
            eprintln!("aethyme mcp front-door: the reaper thread panicked");
        }
        self.shared.stop_everything();
        Ok(())
    }
}

fn refuse_busy(mut stream: TcpStream) {
    // The connection is dropped right after; a failed write changes nothing.
    if stream
        .set_write_timeout(Some(Duration::from_secs(1)))
        .is_ok()
    {
        answered(stream.write_all(
            b"HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        ));
    }
}

fn reap_loop(shared: &Arc<Shared>, stop: &std::sync::mpsc::Receiver<()>, address: SocketAddr) {
    loop {
        match stop.recv_timeout(shared.config.reap_every) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        reap(shared);
        if let Some(idle_exit) = shared.config.idle_exit {
            let idle = lock(&shared.last_request).elapsed() >= idle_exit
                && lock(&shared.sessions).is_empty()
                && lock(&shared.launches)
                    .values()
                    .all(|entry| entry.in_flight == 0);
            if idle {
                shared.request_stop(address);
                return;
            }
        }
    }
}

fn reap(shared: &Arc<Shared>) {
    let expired: Vec<String> = lock(&shared.sessions)
        .iter()
        .filter(|(_, session)| {
            session.closed.load(Ordering::Acquire)
                || lock(&session.last_used).elapsed() >= shared.config.session_idle
        })
        .map(|(id, _)| id.clone())
        .collect();
    for id in expired {
        shared.drop_session(&id);
    }
    let idle: Vec<(String, Arc<dyn HttpUpstream>)> = lock(&shared.launches)
        .iter()
        .filter_map(|(name, entry)| match &entry.launch {
            Ok(Some(ServerLaunch::Http { upstream, .. }))
                if entry.in_flight == 0
                    && entry.last_used.elapsed() >= shared.config.upstream_idle
                    && upstream.running() =>
            {
                Some((name.clone(), Arc::clone(upstream)))
            }
            _ => None,
        })
        .collect();
    for (_, upstream) in idle {
        let started = Instant::now();
        upstream.stop();
        shared.event(
            "http",
            "upstream_stopped",
            Some("idle"),
            BTreeMap::from([("stop".to_string(), elapsed_ms(started))]),
            false,
        );
    }
}

// ---------------------------------------------------------------------------
// HTTP

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn count(&self, name: &str) -> usize {
        self.headers.iter().filter(|(key, _)| key == name).count()
    }
}

/// An early answer: status, reason, JSON body fields.
struct Refusal {
    status: u16,
    code: &'static str,
    message: String,
}

fn refusal(status: u16, code: &'static str, message: impl Into<String>) -> Refusal {
    Refusal {
        status,
        code,
        message: message.into(),
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

fn read_capped_line(
    reader: &mut impl BufRead,
    line: &mut String,
    left: &mut usize,
) -> io::Result<usize> {
    let limit = u64::try_from(*left).unwrap_or(u64::MAX).saturating_add(1);
    let read = reader.take(limit).read_line(line)?;
    if read > *left {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "head too large"));
    }
    *left -= read;
    Ok(read)
}

/// Read one request. `precheck` sees the request line and headers (an empty
/// body) and can refuse it before any body is read, so an unauthenticated
/// client never makes the door buffer a large body.
fn read_request(
    stream: &TcpStream,
    precheck: &dyn Fn(&Request) -> Result<(), Refusal>,
) -> Result<Request, Refusal> {
    let bad = |message: &str| refusal(400, "bad_request", message);
    stream
        .set_read_timeout(Some(READ_TIMEOUT))
        .map_err(|_| bad("socket"))?;
    let mut reader = BufReader::new(stream.try_clone().map_err(|_| bad("socket"))?);
    let mut left = MAX_HEAD_BYTES;
    let mut line = String::new();
    if read_capped_line(&mut reader, &mut line, &mut left)
        .map_err(|_| bad("unreadable request line"))?
        == 0
    {
        return Err(bad("empty request"));
    }
    let mut parts = line.split_whitespace();
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next())
    else {
        return Err(bad("malformed request line"));
    };
    if !version.starts_with("HTTP/1.") {
        return Err(bad("unsupported HTTP version"));
    }
    let (method, target) = (method.to_string(), target.to_string());
    let mut headers: Vec<(String, String)> = Vec::new();
    loop {
        let mut header_line = String::new();
        if read_capped_line(&mut reader, &mut header_line, &mut left)
            .map_err(|_| bad("unreadable header"))?
            == 0
        {
            return Err(bad("truncated headers"));
        }
        let header_line = header_line.trim_end();
        if header_line.is_empty() {
            break;
        }
        if headers.len() >= MAX_HEADERS {
            return Err(bad("too many headers"));
        }
        let Some((name, value)) = header_line.split_once(':') else {
            return Err(bad("malformed header"));
        };
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
    }
    let mut request = Request {
        method,
        path: target,
        headers,
        body: Vec::new(),
    };
    precheck(&request)?;
    let headers = &request.headers;
    if headers.iter().any(|(name, _)| name == "transfer-encoding") {
        return Err(refusal(
            411,
            "length_required",
            "send Content-Length, not a chunked body",
        ));
    }
    let length = match headers.iter().find(|(name, _)| name == "content-length") {
        Some((_, value)) => value
            .parse::<usize>()
            .map_err(|_| bad("bad Content-Length"))?,
        None => 0,
    };
    if length > MAX_MESSAGE_BYTES {
        return Err(refusal(413, "too_large", "the request body is too large"));
    }
    let mut body = vec![0u8; length];
    reader
        .read_exact(&mut body)
        .map_err(|_| bad("truncated body"))?;
    request.body = body;
    Ok(request)
}

fn write_head(
    stream: &mut TcpStream,
    status: u16,
    headers: &[(String, String)],
    length: Option<usize>,
) -> io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status} {}\r\nConnection: close\r\n",
        reason_phrase(status)
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if let Some(length) = length {
        head.push_str(&format!("Content-Length: {length}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())
}

fn respond(
    stream: &mut TcpStream,
    status: u16,
    headers: &[(String, String)],
    body: &[u8],
) -> io::Result<()> {
    write_head(stream, status, headers, Some(body.len()))?;
    stream.write_all(body)?;
    stream.flush()
}

fn respond_json(
    stream: &mut TcpStream,
    status: u16,
    extra: &[(String, String)],
    body: &[u8],
) -> io::Result<()> {
    let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    headers.extend_from_slice(extra);
    respond(stream, status, &headers, body)
}

/// A client that left before its answer is not worth reporting.
fn answered(result: io::Result<()>) {
    drop(result);
}

fn respond_refusal(stream: &mut TcpStream, refused: &Refusal) -> io::Result<()> {
    let mut extra = Vec::new();
    if refused.status == 401 {
        extra.push(("WWW-Authenticate".to_string(), "Bearer".to_string()));
    }
    if refused.status == 405 {
        extra.push(("Allow".to_string(), "POST, DELETE".to_string()));
    }
    let body = json!({"error": refused.code, "message": refused.message});
    respond_json(stream, refused.status, &extra, body.to_string().as_bytes())
}

fn handle_connection(shared: &Arc<Shared>, mut stream: TcpStream) {
    if stream.set_write_timeout(Some(WRITE_TIMEOUT)).is_err() {
        return;
    }
    let _span = crate::phase_telemetry::span("mcp_front_door_route");
    shared.counters.requests.fetch_add(1, Ordering::Relaxed);
    *lock(&shared.last_request) = Instant::now();
    let outcome = match read_request(&stream, &|request| precheck(shared, request)) {
        Ok(request) => dispatch(shared, &mut stream, &request),
        Err(refused) => Err(refused),
    };
    if let Err(refused) = outcome {
        if refused.status == 401 {
            shared.counters.auth_refused.fetch_add(1, Ordering::Relaxed);
            crate::phase_telemetry::add("mcp_front_door_auth_refused", Duration::ZERO);
            shared.event(
                "-",
                "auth_refused",
                Some(refused.code),
                BTreeMap::new(),
                true,
            );
        } else {
            shared.counters.refused.fetch_add(1, Ordering::Relaxed);
            crate::phase_telemetry::add("mcp_front_door_request_refused", Duration::ZERO);
            if matches!(refused.status, 403 | 404) {
                shared.event(
                    "-",
                    "request_refused",
                    Some(refused.code),
                    BTreeMap::new(),
                    true,
                );
            }
        }
        answered(respond_refusal(&mut stream, &refused));
    }
}

fn host_matches(host: &str, port: u16) -> bool {
    [
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ]
    .iter()
    .any(|allowed| host.eq_ignore_ascii_case(allowed))
}

fn authorize(shared: &Shared, request: &Request) -> Result<(), Refusal> {
    let denied = || refusal(401, "unauthorized", "a valid bearer token is required");
    if request.count("authorization") != 1 {
        return Err(denied());
    }
    let header = request.header("authorization").unwrap_or_default();
    let presented = header
        .split_once(' ')
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, token)| token.trim())
        .ok_or_else(denied)?;
    let expected = shared.config.tokens.read().map_err(|error| {
        refusal(
            503,
            "token_unavailable",
            format!("the front-door token cannot be used ({error})"),
        )
    })?;
    if constant_time_eq(presented.as_bytes(), expected.as_bytes()) {
        Ok(())
    } else {
        Err(denied())
    }
}

fn valid_server_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= SERVER_NAME_MAX
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// What every request must pass before its body is read: the Host and
/// Origin checks, then the token.
fn precheck(shared: &Shared, request: &Request) -> Result<(), Refusal> {
    // Anything from a browser page, or aimed at another name, goes first.
    if request.count("host") != 1
        || !host_matches(request.header("host").unwrap_or_default(), shared.port)
    {
        return Err(refusal(
            403,
            "host_refused",
            "the Host header is not this endpoint",
        ));
    }
    if request.header("origin").is_some() {
        return Err(refusal(
            403,
            "origin_refused",
            "requests with an Origin header are refused",
        ));
    }
    authorize(shared, request)?;
    Ok(())
}

fn dispatch(
    shared: &Arc<Shared>,
    stream: &mut TcpStream,
    request: &Request,
) -> Result<(), Refusal> {
    if request.path == STATUS_PATH {
        if request.method != "GET" {
            return Err(refusal(405, "method_not_allowed", "GET only"));
        }
        let body = status_json(shared).to_string();
        answered(respond_json(stream, 200, &[], body.as_bytes()));
        return Ok(());
    }
    let Some(name) = request.path.strip_prefix(MCP_PREFIX) else {
        return Err(refusal(404, "not_found", "no such endpoint"));
    };
    if !valid_server_name(name) {
        return Err(refusal(404, "not_found", "no such server"));
    }
    let launch = match shared.launch(name) {
        Ok(Some(launch)) => launch,
        Ok(None) => return Err(refusal(404, "unknown_server", "no such shared server")),
        Err(reason) => {
            return Err(refusal(
                503,
                "server_unavailable",
                format!("the server cannot be served: {reason}"),
            ));
        }
    };
    match launch {
        ServerLaunch::Stdio(connector) => stdio_request(shared, stream, request, name, &connector),
        ServerLaunch::Http { upstream, .. } => {
            proxy_request(shared, stream, request, name, &upstream)
        }
    }
}

fn status_json(shared: &Arc<Shared>) -> Value {
    let counters = &shared.counters;
    let launches = lock(&shared.launches);
    let mut servers = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for name in shared.resolver.names() {
        let entry = launches.get(&name);
        let (kind, running, authenticated) = match entry.map(|entry| &entry.launch) {
            Some(Ok(Some(ServerLaunch::Http { upstream, .. }))) => (
                "http",
                Some(upstream.running()),
                Some(upstream.authenticated()),
            ),
            Some(Ok(Some(ServerLaunch::Stdio(connector)))) => (connector.kind(), None, None),
            _ => ("not_resolved_yet", None, None),
        };
        if authenticated == Some(false) {
            warnings.push(format!(
                "{name}: its HTTP upstream listens on an unauthenticated loopback port \
                 (explicit opt-in); any local process can reach it"
            ));
        }
        servers.push(json!({
            "name": name,
            "kind": kind,
            "upstream_running": running,
            "upstream_authenticated": authenticated,
        }));
    }
    json!({
        "schema": STATUS_SCHEMA,
        "pid": std::process::id(),
        "port": shared.port,
        "uptime_ms": elapsed_ms(shared.started),
        "sessions": lock(&shared.sessions).len(),
        "connections": shared.connections.load(Ordering::Relaxed),
        "open_files": open_files::usage(),
        "counters": {
            "requests": counters.requests.load(Ordering::Relaxed),
            "auth_refused": counters.auth_refused.load(Ordering::Relaxed),
            "refused": counters.refused.load(Ordering::Relaxed),
            "sessions_opened": counters.sessions_opened.load(Ordering::Relaxed),
            "sessions_closed": counters.sessions_closed.load(Ordering::Relaxed),
            "proxied": counters.proxied.load(Ordering::Relaxed),
            "upstream_errors": counters.upstream_errors.load(Ordering::Relaxed),
            "mcp_upstream_non_json_line":
                counters.mcp_upstream_non_json_line.load(Ordering::Relaxed),
            "mcp_upstream_unmatched_response":
                counters.mcp_upstream_unmatched_response.load(Ordering::Relaxed),
        },
        "servers": servers,
        "warnings": warnings,
    })
}

// ---------------------------------------------------------------------------
// Stdio upstreams (through the hub's multiplexer)

fn new_session_id() -> io::Result<String> {
    Ok(super::secret::random_bytes()?
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn stdio_request(
    shared: &Arc<Shared>,
    stream: &mut TcpStream,
    request: &Request,
    server: &str,
    connector: &Arc<dyn StdioConnector>,
) -> Result<(), Refusal> {
    match request.method.as_str() {
        "POST" => {}
        "DELETE" => {
            let id = request
                .header("mcp-session-id")
                .ok_or_else(|| refusal(400, "missing_session", "Mcp-Session-Id is required"))?;
            let session = session_for(shared, id, server)?;
            drop(session);
            shared.drop_session(id);
            answered(respond(stream, 204, &[], b""));
            return Ok(());
        }
        _ => {
            return Err(refusal(
                405,
                "no_event_stream",
                "this server offers no server-initiated stream; POST requests only",
            ));
        }
    }
    let message: Value = serde_json::from_slice(&request.body)
        .map_err(|_| refusal(400, "bad_json", "the body is not one JSON-RPC message"))?;
    if !message.is_object() {
        return Err(refusal(
            400,
            "batch_unsupported",
            "send one JSON-RPC message per request",
        ));
    }
    let kind = jsonrpc::kind(&message);
    let method = message.get("method").and_then(Value::as_str);
    let Some(id) = request.header("mcp-session-id") else {
        if kind == Kind::Request && method == Some("initialize") {
            return open_session(shared, stream, request, server, connector);
        }
        return Err(refusal(
            400,
            "missing_session",
            "initialize first; Mcp-Session-Id is required",
        ));
    };
    let session = session_for(shared, id, server)?;
    *lock(&session.last_used) = Instant::now();
    match kind {
        Kind::Notification | Kind::Response => {
            if write_line(&session, &request.body).is_err() {
                shared.drop_session(id);
                return Err(refusal(
                    404,
                    "session_lost",
                    "the session ended; initialize again",
                ));
            }
            answered(respond(stream, 202, &[], b""));
            Ok(())
        }
        Kind::Request => {
            let request_id = message.get("id").cloned().unwrap_or(Value::Null);
            let answer = round_trip(&session, &request.body, &request_id);
            match answer {
                Ok(reply) => {
                    answered(respond_json(stream, 200, &[], &reply));
                }
                Err(reason) => {
                    shared.drop_session(id);
                    let reply = jsonrpc::retryable_error(request_id, &reason);
                    answered(respond_json(stream, 200, &[], reply.to_string().as_bytes()));
                }
            }
            Ok(())
        }
        Kind::Invalid => Err(refusal(400, "invalid_message", "not a JSON-RPC message")),
    }
}

fn session_for(shared: &Shared, id: &str, server: &str) -> Result<Arc<StdioSession>, Refusal> {
    let session = lock(&shared.sessions).get(id).cloned();
    match session {
        Some(session) if session.server == server && !session.closed.load(Ordering::Acquire) => {
            Ok(session)
        }
        _ => Err(refusal(
            404,
            "unknown_session",
            "the session does not exist; initialize again",
        )),
    }
}

fn write_line(session: &StdioSession, body: &[u8]) -> io::Result<()> {
    let mut writer = lock(&session.writer);
    writer.write_all(body)?;
    writer.write_all(b"\n")?;
    writer.flush()
}

/// Send one request and wait for the reply with the same id.
fn round_trip(session: &Arc<StdioSession>, body: &[u8], id: &Value) -> Result<Vec<u8>, String> {
    let key = id.to_string();
    let (sender, receiver) = channel();
    {
        let mut waiters = lock(&session.waiters);
        if session.closed.load(Ordering::Acquire) {
            return Err("the session ended".into());
        }
        if waiters.contains_key(&key) {
            return Err("a request with this id is already in flight".into());
        }
        waiters.insert(key.clone(), sender);
    }
    if write_line(session, body).is_err() {
        lock(&session.waiters).remove(&key);
        session.close();
        return Err("the upstream connection closed".into());
    }
    let outcome = receiver.recv_timeout(REQUEST_TIMEOUT);
    lock(&session.waiters).remove(&key);
    outcome.map_err(|error| match error {
        RecvTimeoutError::Timeout => "the upstream did not answer in time".to_string(),
        RecvTimeoutError::Disconnected => "the upstream connection closed".to_string(),
    })
}

fn open_session(
    shared: &Arc<Shared>,
    stream: &mut TcpStream,
    request: &Request,
    server: &str,
    connector: &Arc<dyn StdioConnector>,
) -> Result<(), Refusal> {
    let started = Instant::now();
    let _span = crate::phase_telemetry::span("mcp_front_door_session_open");
    if lock(&shared.sessions).len() >= MAX_SESSIONS {
        return Err(refusal(503, "too_many_sessions", "too many open sessions"));
    }
    let (channel, reply) = connector.connect(&request.body).map_err(|reason| {
        shared.event(
            server,
            "session_refused",
            Some(&reason),
            BTreeMap::new(),
            true,
        );
        refusal(
            503,
            "upstream_unavailable",
            format!("the server cannot be shared now: {reason}"),
        )
    })?;
    let id = new_session_id().map_err(|_| refusal(500, "no_randomness", "no session id"))?;
    let session = Arc::new(StdioSession {
        server: server.to_string(),
        writer: Mutex::new(channel.writer),
        waiters: Mutex::new(HashMap::new()),
        last_used: Mutex::new(Instant::now()),
        closed: AtomicBool::new(false),
    });
    let reader_session = Arc::clone(&session);
    let reader_shared = Arc::clone(shared);
    let reader_server = server.to_string();
    let mut reader = channel.reader;
    thread::Builder::new()
        .name("mcp-front-door-session".into())
        .spawn(move || read_upstream(&reader_shared, &reader_server, &reader_session, &mut reader))
        .map_err(|_| refusal(500, "no_thread", "could not start a session reader"))?;
    lock(&shared.sessions).insert(id.clone(), session);
    shared
        .counters
        .sessions_opened
        .fetch_add(1, Ordering::Relaxed);
    shared.event(
        server,
        "session_opened",
        None,
        BTreeMap::from([("session_open".to_string(), elapsed_ms(started))]),
        false,
    );
    if respond_json(
        stream,
        200,
        &[("Mcp-Session-Id".to_string(), id.clone())],
        &reply,
    )
    .is_err()
    {
        shared.drop_session(&id);
    }
    Ok(())
}

/// Route every reply line from the upstream to the request waiting for it.
/// Server-initiated messages are dropped: no stream is offered for them.
/// A line that is not JSON, and a response nobody waits for (a server
/// answering a notification, for one), are counted and dropped.
fn read_upstream(
    shared: &Arc<Shared>,
    server: &str,
    session: &Arc<StdioSession>,
    reader: &mut Box<dyn BufRead + Send>,
) {
    while let Ok(Some(line)) = read_message(reader) {
        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
            shared
                .counters
                .mcp_upstream_non_json_line
                .fetch_add(1, Ordering::Relaxed);
            shared.event(
                server,
                "upstream_non_json_line",
                // A fixed reason, never the text (it may hold tokens), so the
                // throttle key does not depend on what the server prints.
                Some("non_json_line"),
                BTreeMap::new(),
                true,
            );
            continue;
        };
        if jsonrpc::kind(&message) != Kind::Response {
            continue;
        }
        let key = message.get("id").map(Value::to_string).unwrap_or_default();
        let sender = lock(&session.waiters).remove(&key);
        match sender {
            // A request that gave up waiting has dropped its receiver.
            Some(sender) => drop(sender.send(line)),
            None => {
                shared
                    .counters
                    .mcp_upstream_unmatched_response
                    .fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    session.close();
}

// ---------------------------------------------------------------------------
// HTTP upstreams (proxy)

fn proxy_request(
    shared: &Arc<Shared>,
    stream: &mut TcpStream,
    request: &Request,
    server: &str,
    upstream: &Arc<dyn HttpUpstream>,
) -> Result<(), Refusal> {
    if !matches!(request.method.as_str(), "POST" | "GET" | "DELETE") {
        return Err(refusal(405, "method_not_allowed", "POST, GET or DELETE"));
    }
    shared.track(server, 1);
    let outcome = proxy_once(shared, stream, request, server, upstream);
    shared.track(server, -1);
    outcome
}

fn proxy_once(
    shared: &Arc<Shared>,
    stream: &mut TcpStream,
    request: &Request,
    server: &str,
    upstream: &Arc<dyn HttpUpstream>,
) -> Result<(), Refusal> {
    let started = Instant::now();
    let was_running = upstream.running();
    let address = upstream.ensure_running().map_err(|reason| {
        shared
            .counters
            .upstream_errors
            .fetch_add(1, Ordering::Relaxed);
        shared.event(
            server,
            "upstream_failed",
            Some(&reason),
            BTreeMap::new(),
            true,
        );
        refusal(
            503,
            "upstream_unavailable",
            format!("the server did not start: {reason}"),
        )
    })?;
    if !was_running {
        shared.event(
            server,
            "upstream_started",
            None,
            BTreeMap::from([("upstream_start".to_string(), elapsed_ms(started))]),
            false,
        );
    }
    let target = Target {
        address: SocketAddr::from((Ipv4Addr::LOCALHOST, address.port)),
        path: if address.path.is_empty() {
            DEFAULT_PATH.to_string()
        } else {
            address.path.clone()
        },
    };
    // Only these cross to the upstream: never the client's Authorization,
    // cookies or Origin.
    let mut headers: Vec<(&str, String)> = Vec::new();
    for (wire, lower) in [
        ("Content-Type", "content-type"),
        ("Accept", "accept"),
        ("Mcp-Session-Id", "mcp-session-id"),
        ("MCP-Protocol-Version", "mcp-protocol-version"),
        ("Last-Event-ID", "last-event-id"),
    ] {
        if let Some(value) = request.header(lower) {
            headers.push((wire, value.to_string()));
        }
    }
    if let Some(token) = &address.bearer {
        headers.push(("Authorization", format!("Bearer {token}")));
    }
    let body = (request.method == "POST").then_some(request.body.as_slice());
    // A GET event stream has no idle bound; everything else does.
    let idle = (request.method != "GET").then_some(REQUEST_TIMEOUT);
    let response =
        http::request(&target, &request.method, &headers, body, idle).map_err(|error| {
            shared
                .counters
                .upstream_errors
                .fetch_add(1, Ordering::Relaxed);
            refusal(
                502,
                "upstream_error",
                format!("the upstream did not answer ({:?})", error.kind()),
            )
        })?;
    shared.counters.proxied.fetch_add(1, Ordering::Relaxed);
    let mut out_headers: Vec<(String, String)> = Vec::new();
    for (wire, lower) in [
        ("Content-Type", "content-type"),
        ("Mcp-Session-Id", "mcp-session-id"),
        ("MCP-Protocol-Version", "mcp-protocol-version"),
        ("Cache-Control", "cache-control"),
    ] {
        if let Some(value) = response.header(lower) {
            out_headers.push((wire.to_string(), value.to_string()));
        }
    }
    let chunked = response
        .header("transfer-encoding")
        .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"));
    let length = if chunked {
        None
    } else {
        response
            .header("content-length")
            .and_then(|value| value.parse::<usize>().ok())
    };
    let status = response.status;
    if write_head(stream, status, &out_headers, length).is_err() {
        return Ok(());
    }
    let mut body = response.body;
    let mut buffer = vec![0u8; 16 * 1024];
    loop {
        match body.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                if stream.write_all(&buffer[..read]).is_err() || stream.flush().is_err() {
                    break;
                }
            }
        }
    }
    Ok(())
}
