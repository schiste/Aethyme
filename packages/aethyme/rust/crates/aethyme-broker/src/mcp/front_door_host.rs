//! The front door on a real host: the trusted-server resolver, the
//! processes and hub attachments behind it, and `aethyme mcp front-door`.
//!
//! The server set is the host's `<host state>/mcp/services.toml` (a file the
//! owner edits; repository entries are never served) restricted to
//! `mode = "shared"` entries. [`HostResolver`] is the narrow seam
//! ([`TrustedServerResolver`]) a stronger trust model plugs into.
//!
//! - A shared **stdio** server is reached through the hub's multiplexer
//!   ([`HubConnector`]): each HTTP session is one hub client of the single
//!   upstream.
//! - A shared **stdio** server with `front_door_upstream = "process"`
//!   (Playwright's default) is run by the front door as one process per
//!   HTTP session ([`ProcessConnector`]): its own process group, no TCP
//!   port, stopped when the session ends or goes idle.
//! - A shared **http** server is run by the front door itself
//!   ([`ManagedProcess`]): argv from the entry with `{port}` replaced by a
//!   free loopback port, in its own process group, listener ownership
//!   verified, stopped after an idle period. Without an upstream bearer
//!   (`http_auth = "none"`, which needs `http_unauthenticated = true`) its
//!   port is open to every local process: an explicit opt-in that
//!   `front-door status` warns about.
//!
//! Commands: `serve` (foreground), `start` (idempotent, detached, on
//! demand), `status`, `stop`, `token path|rotate`.

use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::checkouts::GitCheckouts;
use super::config::{self, HttpAuth, Mode, Sources, Transport};
use super::front_door::{
    DEFAULT_PORT, FrontDoor, FrontDoorConfig, HttpUpstream, STATE_FILE, STATUS_PATH, STATUS_SCHEMA,
    ServerLaunch, StdioChannel, StdioConnector, StopHandle, TOKEN_ENV, TokenStore,
    TrustedServerResolver, UpstreamAddr,
};
use super::hub_client;
use super::jsonrpc::{read_json_message, read_message};
use super::key::{self, Caller, Plan};
use super::listen::{self, Listeners};
use crate::exit_status;

pub const USAGE: &str = "\
  aethyme mcp front-door start|status|stop [--port <n>] [--json]
      One fixed loopback HTTP endpoint (default 127.0.0.1:47290) for every
      shared server: agents use `url = http://127.0.0.1:<port>/mcp/<name>`
      with the host bearer token and no per-agent process. `start` is
      idempotent and detached (run it on demand, for example from a login
      item); `status` shows the pid, port, counters and each server; `stop`
      sends SIGTERM to the verified front door. Binds loopback only, refuses
      requests without or with a wrong token, any Origin header and a Host
      that is not the endpoint, and serves only mode = \"shared\" entries of
      the host's services.toml (a client never chooses a command).
  aethyme mcp front-door serve [--port <n>]
      Internal: the foreground server `start` launches.
  aethyme mcp front-door token path|rotate [--json]
      `path` prints the 0600 token file (<host state>/mcp/front-door.token);
      `rotate` replaces the token: a running front door uses the new one at
      once, clients must be given it (`export AETHYME_MCP_TOKEN=$(cat <path>)`
      for env-based entries, or `aethyme mcp repair --front-door --apply` for
      entries that carry it literally).
";

const ATTACH_BUDGET: Duration = Duration::from_secs(10);
const FAILURE_BACKOFF: Duration = Duration::from_secs(5);
const LOG_LIMIT: u64 = 8 * 1024 * 1024;
const START_WAIT: Duration = Duration::from_secs(10);
/// Overrides [`START_WAIT`], in milliseconds. A test makes `start` give up
/// at once to prove that a timed-out start leaves no server behind.
const START_WAIT_ENV: &str = "AETHYME_MCP_FRONT_DOOR_START_WAIT_MS";

fn start_wait() -> Duration {
    std::env::var(START_WAIT_ENV)
        .ok()
        .and_then(|text| text.parse::<u64>().ok())
        .map_or(START_WAIT, Duration::from_millis)
}

/// Stops a `serve` child that `start` gave up on. It runs in its own session
/// (its pid is its group), so a slow start that finished binding after
/// `start` returned used to stay up for hours, owned by nobody. SIGTERM
/// first (the state file is removed on the way out), SIGKILL after a grace
/// period, and always reaped.
fn stop_unanswered_child(mut child: Child) {
    let Ok(group) = libc::pid_t::try_from(child.id()) else {
        drop(child.kill());
        drop(child.wait());
        return;
    };
    for (signal, wait) in [(libc::SIGTERM, 3), (libc::SIGKILL, 5)] {
        // SAFETY: killpg takes no pointers; the group is our own child's
        // (setsid at spawn) and the child is not yet reaped.
        let _signalled = unsafe { libc::killpg(group, signal) };
        let deadline = Instant::now() + Duration::from_secs(wait);
        while Instant::now() < deadline {
            if child.try_wait().ok().flatten().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    drop(child.wait());
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Server names compare with `_` and `-` alike: agents name entries
/// `mordor_staging`, services.toml names them `mordor-staging`.
pub fn canonical_name(name: &str) -> String {
    name.replace('_', "-")
}

// ---------------------------------------------------------------------------
// The resolver

/// Serves the host file's shared entries.
pub struct HostResolver {
    /// `<host state>/mcp`.
    mcp_directory: PathBuf,
}

impl HostResolver {
    pub fn new(mcp_directory: &Path) -> Self {
        Self {
            mcp_directory: mcp_directory.to_path_buf(),
        }
    }

    fn load(&self) -> config::Loaded {
        config::load(
            &Sources {
                host_file: Some(self.mcp_directory.join("services.toml")),
                repository: None,
                trusted_digests: Vec::new(),
            },
            &GitCheckouts,
            None,
        )
    }
}

impl TrustedServerResolver for HostResolver {
    fn names(&self) -> Vec<String> {
        self.load()
            .entries
            .iter()
            .filter(|entry| entry.mode == Mode::Shared)
            .map(|entry| entry.name.clone())
            .collect()
    }

    fn resolve(&self, name: &str) -> Result<Option<ServerLaunch>, String> {
        let wanted = canonical_name(name);
        let loaded = self.load();
        let Some(entry) = loaded
            .entries
            .iter()
            .find(|entry| canonical_name(&entry.name) == wanted && entry.mode == Mode::Shared)
        else {
            let refusals: Vec<&str> = loaded
                .errors
                .iter()
                .filter(|error| {
                    error
                        .entry
                        .as_deref()
                        .is_some_and(|entry| canonical_name(entry) == wanted)
                })
                .map(|error| error.code)
                .collect();
            return if refusals.is_empty() {
                Ok(None)
            } else {
                Err(format!("invalid_entry:{}", refusals.join(",")))
            };
        };
        let caller =
            Caller::current(false).map_err(|error| format!("caller:{:?}", error.kind()))?;
        let plan =
            key::plan(entry, &caller, &GitCheckouts).map_err(|failure| failure.code.to_string())?;
        let log_directory = self.mcp_directory.join("front-door");
        match entry.transport {
            Transport::Stdio if entry.front_door_process => Ok(Some(ServerLaunch::Stdio(
                Arc::new(ProcessConnector::new(&plan, log_directory)),
            ))),
            Transport::Stdio => Ok(Some(ServerLaunch::Stdio(Arc::new(HubConnector::new(
                plan,
                log_directory,
            ))))),
            Transport::Http => {
                let path = entry
                    .http_path
                    .clone()
                    .unwrap_or_else(|| super::http::DEFAULT_PATH.to_string());
                let auth = entry.http_auth.clone().unwrap_or(HttpAuth::None);
                let identity = http_identity(&plan.key, &path, &auth);
                let process = ManagedProcess::new(&plan, path, auth, log_directory);
                Ok(Some(ServerLaunch::Http {
                    identity,
                    upstream: Arc::new(process),
                }))
            }
        }
    }
}

/// What makes one HTTP upstream the same as another: the plan's key plus the
/// path and authentication the front door will use, so a changed `http_auth`
/// or `http_path` never reuses a running upstream configured the old way.
pub fn http_identity(key: &str, path: &str, auth: &HttpAuth) -> String {
    let material = json!({"key": key, "http_path": path, "http_auth": auth});
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&material).unwrap_or_default())
    )
}

// ---------------------------------------------------------------------------
// Stdio: through the hub

/// One hub attachment per HTTP session.
pub struct HubConnector {
    plan: Plan,
    /// The trusted by-name route: with an installed, current launchd hub the
    /// front door names the server and the hub resolves trusted configuration
    /// itself, so no argv is passed.
    route: hub_client::ByNameRoute,
    /// Where a session goes when the hub answers `fallback` (its per-version
    /// upstream cap, a restarting upstream): the server runs privately for
    /// that one HTTP session, as `aethyme mcp hub` clients run it privately,
    /// instead of the client getting a 503.
    private: ProcessConnector,
}

impl HubConnector {
    fn new(plan: Plan, log_directory: PathBuf) -> Self {
        let route = hub_client::ByNameRoute {
            name: plan.name.clone(),
            scope: plan.scope,
            repo_root: None,
            from_worktree: false,
        };
        let private = ProcessConnector::new(&plan, log_directory).capped(MAX_PRIVATE_FALLBACKS);
        Self {
            plan,
            route,
            private,
        }
    }
}

/// Why the hub did not serve a session.
pub(super) enum HubFailure {
    /// The hub told this client to run the server privately.
    Fallback(String),
    /// The hub was unreachable, refused, or did not answer.
    Refused(String),
}

type Connected = (StdioChannel, Vec<u8>);

/// How many private fallback processes one server may have at once.
pub(super) const MAX_PRIVATE_FALLBACKS: usize = 8;

/// The fallback reasons that mean "this server cannot be shared with this
/// client" and so get a private process. Every other reason (a server that
/// does not initialize, a busy or unhealthy one) is one a second process
/// would repeat, so it stays a 503.
fn private_fallback(reason: &str) -> bool {
    matches!(reason, "protocol_version" | "upstream_restarting")
}

/// A hub fallback becomes a private server for this one session, as it does
/// for `aethyme mcp hub` clients; any other failure stays a failure.
pub(super) fn or_private(
    outcome: Result<Connected, HubFailure>,
    private: &dyn StdioConnector,
    initialize: &[u8],
) -> Result<Connected, String> {
    match outcome {
        Ok(connected) => Ok(connected),
        Err(HubFailure::Refused(reason)) => Err(reason),
        Err(HubFailure::Fallback(reason)) if !private_fallback(&reason) => Err(reason),
        Err(HubFailure::Fallback(reason)) => {
            let _span = crate::phase_telemetry::span("mcp_front_door_hub_fallback");
            eprintln!(
                "aethyme mcp front-door: the hub fell back ({}); serving this session privately",
                reason
                    .chars()
                    .filter(char::is_ascii_graphic)
                    .take(40)
                    .collect::<String>()
            );
            private.connect(initialize)
        }
    }
}

impl HubConnector {
    fn through_hub(&self, initialize: &[u8]) -> Result<Connected, HubFailure> {
        let (stream, mut reader) =
            hub_client::open_attach(&self.plan, ATTACH_BUDGET, None, Some(&self.route))
                .map_err(HubFailure::Refused)?;
        let mut line = initialize.to_vec();
        line.push(b'\n');
        stream
            .set_read_timeout(Some(hub_client::INITIALIZE_BUDGET))
            .and_then(|()| {
                let mut writer = &stream;
                writer.write_all(&line)
            })
            .map_err(|error| HubFailure::Refused(format!("hub_write:{:?}", error.kind())))?;
        let reply = match read_message(&mut reader) {
            Ok(Some(reply)) => reply,
            _ => return Err(HubFailure::Refused("no_initialize_answer".into())),
        };
        if let Ok(control) = serde_json::from_slice::<Value>(&reply)
            && let Some(kind) = control.get("aethyme_hub").and_then(Value::as_str)
        {
            let reason = control
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or(kind)
                .to_string();
            return Err(if kind == "fallback" {
                HubFailure::Fallback(reason)
            } else {
                HubFailure::Refused(reason)
            });
        }
        stream
            .set_read_timeout(None)
            .map_err(|_| HubFailure::Refused("hub_socket_unusable".into()))?;
        Ok((
            StdioChannel {
                writer: Box::new(stream),
                reader: Box::new(reader),
            },
            reply,
        ))
    }
}

impl StdioConnector for HubConnector {
    fn connect(&self, initialize: &[u8]) -> Result<Connected, String> {
        or_private(self.through_hub(initialize), &self.private, initialize)
    }
}

// ---------------------------------------------------------------------------
// Stdio: one process per HTTP session

const PROCESS_INITIALIZE_BUDGET: Duration = Duration::from_secs(30);

/// A server process owned by one front-door session. Dropping it closes the
/// server's stdin and stops its whole process group.
struct SessionProcess {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    /// Counts this process against its server's private-fallback cap.
    _slot: Option<PrivateSlot>,
}

/// One live private fallback process of a server; frees its place when the
/// session's process is dropped.
struct PrivateSlot(Arc<AtomicUsize>);

impl Drop for PrivateSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Write for SessionProcess {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match self.stdin.as_mut() {
            Some(stdin) => stdin.write(buffer),
            None => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self.stdin.as_mut() {
            Some(stdin) => stdin.flush(),
            None => Ok(()),
        }
    }
}

impl Drop for SessionProcess {
    fn drop(&mut self) {
        let _span = crate::phase_telemetry::span("mcp_front_door_upstream_stop");
        self.stdin = None;
        let Some(mut child) = self.child.take() else {
            return;
        };
        let Ok(group) = libc::pid_t::try_from(child.id()) else {
            drop(child.kill());
            drop(child.wait());
            return;
        };
        // SAFETY: killpg takes no pointers; the group is our own child's
        // (process_group(0) at spawn) and the child is not yet reaped.
        let _signalled = unsafe { libc::killpg(group, libc::SIGTERM) };
        // Reap it off this thread: a server that ignores SIGTERM is killed
        // after a few seconds without holding the session lock.
        let reaper = std::thread::Builder::new()
            .name("mcp-front-door-reap".into())
            .spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < deadline {
                    if child.try_wait().ok().flatten().is_some() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                // SAFETY: as above; the group is ours and the child unreaped.
                let _killed = unsafe { libc::killpg(group, libc::SIGKILL) };
                drop(child.wait());
            });
        drop(reaper);
    }
}

/// Runs a stdio server as one process per front-door session: no hub, no TCP
/// port. The argv, working directory and environment come from the trusted
/// plan, never from the client.
pub struct ProcessConnector {
    argv: Vec<String>,
    cwd: PathBuf,
    env: Vec<(OsString, OsString)>,
    log: PathBuf,
    /// Hub-fallback processes only: how many are live, and the most allowed.
    cap: Option<(Arc<AtomicUsize>, usize)>,
}

impl ProcessConnector {
    /// The processes this connector starts count against `max` (shared with
    /// nothing else); past it `connect` fails with `private_cap`.
    fn capped(mut self, max: usize) -> Self {
        self.cap = Some((Arc::new(AtomicUsize::new(0)), max));
        self
    }

    #[cfg(test)]
    pub(super) fn from_parts(argv: Vec<String>, cwd: PathBuf, log: PathBuf, max: usize) -> Self {
        Self {
            argv,
            cwd,
            env: Vec::new(),
            log,
            cap: None,
        }
        .capped(max)
    }

    fn new(plan: &Plan, log_directory: PathBuf) -> Self {
        Self {
            argv: plan.resolution.argv.clone(),
            cwd: plan.cwd.clone(),
            env: plan.environment.0.clone(),
            log: log_directory.join(format!("process-{}.log", plan.key_short)),
            cap: None,
        }
    }
}

fn open_capped_log(path: &Path) -> io::Result<std::fs::File> {
    use std::os::unix::fs::DirBuilderExt;
    if let Some(directory) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
    }
    if std::fs::metadata(path).is_ok_and(|metadata| metadata.len() > LOG_LIMIT) {
        std::fs::remove_file(path)?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
}

impl StdioConnector for ProcessConnector {
    fn kind(&self) -> &'static str {
        "stdio_process"
    }

    fn connect(&self, initialize: &[u8]) -> Result<(StdioChannel, Vec<u8>), String> {
        let _span = crate::phase_telemetry::span("mcp_front_door_upstream_start");
        if self.argv.is_empty() {
            return Err("empty_argv".into());
        }
        let slot = match &self.cap {
            Some((live, max)) => {
                if live.fetch_add(1, Ordering::AcqRel) >= *max {
                    live.fetch_sub(1, Ordering::AcqRel);
                    return Err("private_cap".into());
                }
                Some(PrivateSlot(Arc::clone(live)))
            }
            None => None,
        };
        let log = open_capped_log(&self.log)
            .map_err(|error| format!("upstream_log:{:?}", error.kind()))?;
        let mut child = Command::new(&self.argv[0])
            .args(&self.argv[1..])
            .current_dir(&self.cwd)
            .env_clear()
            .envs(self.env.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(log)
            .process_group(0)
            .spawn()
            .map_err(|error| format!("upstream_spawn_failed:{:?}", error.kind()))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            drop(child.kill());
            drop(child.wait());
            return Err("upstream_pipes_unavailable".into());
        };
        // From here the guard stops the process on any early return.
        let mut process = SessionProcess {
            child: Some(child),
            stdin: Some(stdin),
            _slot: slot,
        };
        let mut line = initialize.to_vec();
        line.push(b'\n');
        process
            .write_all(&line)
            .and_then(|()| process.flush())
            .map_err(|error| format!("upstream_write:{:?}", error.kind()))?;
        // The first line is read on a helper thread so a server that never
        // answers is stopped after the budget instead of hanging the request.
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("mcp-front-door-init".into())
            .spawn(move || {
                let mut reader: Box<dyn BufRead + Send> = Box::new(BufReader::new(stdout));
                let first = read_json_message(&mut reader);
                drop(sender.send((reader, first)));
            })
            .map_err(|_| "no_thread".to_string())?;
        let (reader, first) = receiver
            .recv_timeout(PROCESS_INITIALIZE_BUDGET)
            .map_err(|_| "initialize_timeout".to_string())?;
        let reply = match first {
            Ok(Some(reply)) => reply,
            _ => return Err("no_initialize_answer".into()),
        };
        Ok((
            StdioChannel {
                writer: Box::new(process),
                reader,
            },
            reply,
        ))
    }
}

// ---------------------------------------------------------------------------
// HTTP: a process the front door runs

struct Running {
    child: Child,
    port: u16,
    token: Option<String>,
    /// Holds the 0700 directory a `bearer_file` token lives in.
    _token_directory: tempfile::TempDir,
}

#[derive(Default)]
struct ProcessState {
    running: Option<Running>,
    failed: Option<(Instant, String)>,
}

/// An HTTP server the front door starts and stops.
pub struct ManagedProcess {
    argv: Vec<String>,
    cwd: PathBuf,
    env: Vec<(OsString, OsString)>,
    path: String,
    auth: HttpAuth,
    log: PathBuf,
    state: Mutex<ProcessState>,
}

impl ManagedProcess {
    pub fn new(plan: &Plan, path: String, auth: HttpAuth, log_directory: PathBuf) -> Self {
        Self {
            argv: plan.resolution.argv.clone(),
            cwd: plan.cwd.clone(),
            env: plan.environment.0.clone(),
            path,
            auth,
            log: log_directory.join(format!("upstream-{}.log", plan.key_short)),
            state: Mutex::new(ProcessState::default()),
        }
    }

    fn open_log(&self) -> io::Result<std::fs::File> {
        use std::os::unix::fs::DirBuilderExt;
        if let Some(directory) = self.log.parent() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(directory)?;
        }
        if std::fs::metadata(&self.log).is_ok_and(|metadata| metadata.len() > LOG_LIMIT) {
            std::fs::remove_file(&self.log)?;
        }
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&self.log)
    }

    fn start(&self) -> Result<Running, String> {
        let _span = crate::phase_telemetry::span("mcp_front_door_upstream_start");
        if self.argv.is_empty() {
            return Err("empty_argv".into());
        }
        let port =
            super::http::free_port().map_err(|error| format!("no_free_port:{:?}", error.kind()))?;
        let token = match self.auth {
            HttpAuth::None => None,
            HttpAuth::BearerEnv { .. } | HttpAuth::BearerFile { .. } => Some(
                super::http::new_token()
                    .map_err(|error| format!("token_unavailable:{:?}", error.kind()))?,
            ),
        };
        let token_directory = tempfile::Builder::new()
            .prefix("aethyme-mcp-token-")
            .tempdir()
            .map_err(|error| format!("token_directory:{:?}", error.kind()))?;
        let (extra_argv, token_env) =
            super::http::deliver_token(&self.auth, token.as_deref(), token_directory.path())
                .map_err(|error| format!("token_file:{:?}", error.kind()))?;
        let mut argv = super::http::with_port(&self.argv, port);
        argv.extend(extra_argv);
        let log = self
            .open_log()
            .map_err(|error| format!("upstream_log:{:?}", error.kind()))?;
        let errors = log
            .try_clone()
            .map_err(|error| format!("upstream_log:{:?}", error.kind()))?;
        let mut command = Command::new(&argv[0]);
        command
            .args(&argv[1..])
            .current_dir(&self.cwd)
            .env_clear()
            .envs(self.env.iter().map(|(name, value)| (name, value)))
            .env(super::http::PORT_ENV, port.to_string())
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(errors)
            .process_group(0);
        if let Some((name, value)) = token_env {
            command.env(name, value);
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("upstream_spawn_failed:{:?}", error.kind()))?;
        let mut ready =
            super::http::wait_owned(port, child.id(), &mut child, super::http::LISTEN_TIMEOUT);
        if ready.is_ok() && token.is_some() {
            ready = match super::http::probe_token(port, &self.path).refusal() {
                None => Ok(()),
                Some(reason) => Err(reason),
            };
        }
        if let Err(reason) = ready {
            super::http::stop_child(&mut child);
            return Err(reason);
        }
        Ok(Running {
            child,
            port,
            token,
            _token_directory: token_directory,
        })
    }
}

impl HttpUpstream for ManagedProcess {
    fn ensure_running(&self) -> Result<UpstreamAddr, String> {
        let mut state = lock(&self.state);
        if let Some(running) = state.running.as_mut() {
            if running.child.try_wait().ok().flatten().is_none() {
                return Ok(UpstreamAddr {
                    port: running.port,
                    path: self.path.clone(),
                    bearer: running.token.clone(),
                });
            }
            // It exited: the next request starts a new one.
            state.running = None;
        }
        if let Some((at, reason)) = &state.failed
            && at.elapsed() < FAILURE_BACKOFF
        {
            return Err(reason.clone());
        }
        match self.start() {
            Ok(running) => {
                state.failed = None;
                let address = UpstreamAddr {
                    port: running.port,
                    path: self.path.clone(),
                    bearer: running.token.clone(),
                };
                state.running = Some(running);
                Ok(address)
            }
            Err(reason) => {
                state.failed = Some((Instant::now(), reason.clone()));
                Err(reason)
            }
        }
    }

    fn stop(&self) {
        let running = lock(&self.state).running.take();
        if let Some(mut running) = running {
            super::http::stop_child(&mut running.child);
        }
    }

    fn running(&self) -> bool {
        lock(&self.state)
            .running
            .as_mut()
            .is_some_and(|running| running.child.try_wait().ok().flatten().is_none())
    }

    fn authenticated(&self) -> bool {
        !matches!(self.auth, HttpAuth::None)
    }
}

// ---------------------------------------------------------------------------
// Commands

fn json_requested(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "--json")
}

fn report_error(json: bool, code: &str, message: &str, exit: u8) -> u8 {
    if json {
        println!(
            "{}",
            json!({"schema": super::cli::ERROR_SCHEMA, "code": code, "message": message})
        );
    } else {
        eprintln!("aethyme mcp front-door: {message}");
    }
    exit
}

/// `--port <n>` and `--json`; anything else is a usage error.
fn parse_options(args: &[String]) -> Result<(Option<u16>, bool), String> {
    let mut port = None;
    let mut json = false;
    let mut iterator = args.iter();
    while let Some(arg) = iterator.next() {
        match arg.as_str() {
            "--json" => json = true,
            "--port" => {
                let value = iterator.next().ok_or("--port takes a number")?;
                port = Some(
                    value
                        .parse::<u16>()
                        .ok()
                        .filter(|port| *port != 0)
                        .ok_or("--port takes a number from 1 to 65535")?,
                );
            }
            other => return Err(format!("unexpected argument {other:?}")),
        }
    }
    Ok((port, json))
}

fn mcp_directory() -> Option<PathBuf> {
    super::host_directory()
}

pub fn run(args: &[String]) -> u8 {
    let json = json_requested(args);
    let Some((command, rest)) = args.split_first() else {
        return report_error(
            json,
            "usage",
            "use `aethyme mcp front-door start|status|stop|serve|token`",
            exit_status::USAGE,
        );
    };
    let Some(directory) = mcp_directory() else {
        return report_error(
            json,
            "no_host_state",
            "the host state directory cannot be resolved",
            exit_status::ENVIRONMENT,
        );
    };
    let _span = crate::phase_telemetry::span("mcp_front_door_command");
    match command.as_str() {
        "token" => run_token(rest, &directory),
        "serve" | "start" | "status" | "stop" => match parse_options(rest) {
            Ok((port, json)) => match command.as_str() {
                "serve" => run_serve(&directory, port),
                "start" => run_start(&directory, port, json),
                "status" => run_status(&directory, port, json),
                _ => run_stop(&directory, port, json),
            },
            Err(message) => report_error(json, "usage", &message, exit_status::USAGE),
        },
        other => report_error(
            json,
            "usage",
            &format!("unknown front-door command {other:?}"),
            exit_status::USAGE,
        ),
    }
}

fn run_token(args: &[String], directory: &Path) -> u8 {
    let json = json_requested(args);
    let store = TokenStore::new(directory);
    match args.first().map(String::as_str) {
        Some("path") => {
            if json {
                println!(
                    "{}",
                    json!({"schema": "aethyme.mcp-front-door-token/v1", "path": store.path()})
                );
            } else {
                println!("{}", store.path().display());
            }
            exit_status::SUCCESS
        }
        Some("rotate") => {
            let _span = crate::phase_telemetry::span("mcp_front_door_token_rotate");
            match store.rotate() {
                Ok(_) => {
                    if json {
                        println!(
                            "{}",
                            json!({"schema": "aethyme.mcp-front-door-token/v1", "rotated": true, "path": store.path()})
                        );
                    } else {
                        println!(
                            "aethyme mcp front-door: rotated the token in {}. A running front door \
                             uses it at once; give clients the new value: `export {TOKEN_ENV}=$(cat \
                             {})` for env-based entries, `aethyme mcp repair --front-door --apply` \
                             (with --literal-token) for entries that carry it.",
                            store.path().display(),
                            store.path().display()
                        );
                    }
                    exit_status::SUCCESS
                }
                Err(error) => report_error(
                    json,
                    "token_write_failed",
                    &format!("could not write the token: {error}"),
                    exit_status::ENVIRONMENT,
                ),
            }
        }
        _ => report_error(
            json,
            "usage",
            "use `token path` or `token rotate`",
            exit_status::USAGE,
        ),
    }
}

// --- serve -----------------------------------------------------------------

fn spawn_signal_thread(handle: StopHandle) -> io::Result<()> {
    // SAFETY: `sigset_t` is plain data; sigemptyset/sigaddset only write to
    // the set we own, and pthread_sigmask blocks these signals for the
    // calling thread before any other thread exists, so all inherit it.
    let set = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, signal);
        }
        if libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()) != 0 {
            return Err(io::Error::last_os_error());
        }
        set
    };
    std::thread::Builder::new()
        .name("mcp-front-door-signals".into())
        .spawn(move || {
            let mut signal: libc::c_int = 0;
            // SAFETY: waits on the blocked set built above; `signal` is a
            // valid out pointer for the call's duration.
            let waited = unsafe { libc::sigwait(&set, &mut signal) };
            if waited == 0 {
                handle.stop();
            }
        })
        .map(drop)
}

/// Removes the state file when the door exits.
struct StateGuard(PathBuf);

impl Drop for StateGuard {
    fn drop(&mut self) {
        crate::warn_unrecorded(
            "remove the front-door state file",
            match std::fs::remove_file(&self.0) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                other => other,
            },
        );
    }
}

fn write_state(directory: &Path, port: u16) -> io::Result<StateGuard> {
    let path = directory.join(STATE_FILE);
    let text = json!({"pid": std::process::id(), "port": port, "started_at_ms": super::telemetry::now_ms()});
    // A stale file keeps the mode (and owner) it was made with: start over,
    // so the file is always created 0600 by this process.
    match std::fs::remove_file(&path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)?;
    file.write_all(text.to_string().as_bytes())?;
    Ok(StateGuard(path))
}

fn run_serve(directory: &Path, port: Option<u16>) -> u8 {
    let store = TokenStore::new(directory);
    if let Err(error) = store.load_or_create() {
        return report_error(
            false,
            "token_unusable",
            &format!("the front-door token is unusable: {error}"),
            exit_status::REFUSED,
        );
    }
    let config = FrontDoorConfig::new(
        port.unwrap_or(DEFAULT_PORT),
        store,
        Some(directory.to_path_buf()),
    );
    let door = match FrontDoor::bind(config, Arc::new(HostResolver::new(directory))) {
        Ok(door) => door,
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
            return report_error(
                false,
                "port_in_use",
                &format!(
                    "port {} is already in use (a front door may be running: `aethyme mcp front-door status`)",
                    port.unwrap_or(DEFAULT_PORT)
                ),
                exit_status::REFUSED,
            );
        }
        Err(error) => {
            return report_error(
                false,
                "bind_failed",
                &format!("{error}"),
                exit_status::ENVIRONMENT,
            );
        }
    };
    let bound = match door.local_addr() {
        Ok(address) => address.port(),
        Err(error) => {
            return report_error(
                false,
                "bind_failed",
                &format!("{error}"),
                exit_status::ENVIRONMENT,
            );
        }
    };
    let handle = match door.stop_handle() {
        Ok(handle) => handle,
        Err(error) => {
            return report_error(
                false,
                "bind_failed",
                &format!("{error}"),
                exit_status::ENVIRONMENT,
            );
        }
    };
    if let Err(error) = spawn_signal_thread(handle) {
        return report_error(
            false,
            "signals_unavailable",
            &format!("{error}"),
            exit_status::ENVIRONMENT,
        );
    }
    let _state = match write_state(directory, bound) {
        Ok(guard) => guard,
        Err(error) => {
            return report_error(
                false,
                "state_unwritable",
                &format!("{error}"),
                exit_status::ENVIRONMENT,
            );
        }
    };
    eprintln!("aethyme mcp front-door: listening on 127.0.0.1:{bound}");
    match door.serve() {
        Ok(()) => exit_status::SUCCESS,
        Err(error) => report_error(
            false,
            "serve_failed",
            &format!("{error}"),
            exit_status::FAILED,
        ),
    }
}

// --- start / status / stop -------------------------------------------------

/// The 0600 state file's content: who the front door says it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Recorded {
    pid: u32,
    port: u16,
}

/// Reads the state file the front door wrote. It must be a regular file
/// (not a symlink), owned by this user and not readable by anyone else:
/// otherwise another user could name the pid and port we then trust.
fn read_state(directory: &Path) -> Result<Recorded, String> {
    use std::os::unix::fs::MetadataExt;
    let path = directory.join(STATE_FILE);
    let metadata = std::fs::symlink_metadata(&path).map_err(|_| "no_state_file".to_string())?;
    // SAFETY: geteuid has no arguments and cannot fail.
    let me = unsafe { libc::geteuid() };
    if !metadata.file_type().is_file() || metadata.uid() != me || metadata.mode() & 0o077 != 0 {
        return Err("state_file_not_private".into());
    }
    let text = std::fs::read_to_string(&path).map_err(|_| "state_file_unreadable".to_string())?;
    let state: Value = serde_json::from_str(&text).map_err(|_| "state_file_invalid".to_string())?;
    let field = |name: &str| state.get(name).and_then(Value::as_u64);
    let pid = field("pid").and_then(|pid| u32::try_from(pid).ok());
    let port = field("port").and_then(|port| u16::try_from(port).ok());
    match (pid, port) {
        (Some(pid), Some(port)) if pid > 1 && port != 0 => Ok(Recorded { pid, port }),
        _ => Err("state_file_invalid".into()),
    }
}

fn recorded_port(directory: &Path) -> Option<u16> {
    read_state(directory).ok().map(|state| state.port)
}

/// `(owner uid, command line)` of a process, from `ps`.
fn process_facts(pid: u32) -> Option<(u32, String)> {
    let output = Command::new("/bin/ps")
        .args([
            "-ww",
            "-o",
            "uid=",
            "-o",
            "command=",
            "-p",
            &pid.to_string(),
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let line = text.lines().next()?.trim_start();
    let (uid, command) = line.split_once(char::is_whitespace)?;
    Some((uid.parse().ok()?, command.trim().to_string()))
}

/// Whether `command` is an aethyme binary running `mcp front-door serve`.
///
/// `ps` prints the executable path unquoted, so a path with spaces (every
/// worktree under `Application Support`) is several words. The program is
/// everything before the `mcp front-door serve` words: one word, or a longer
/// text only when it names an existing file, so `python3 /x/aethyme mcp ...`
/// is still refused.
pub(super) fn is_front_door_command(command: &str) -> bool {
    let Some(end) = command.find(" mcp front-door serve") else {
        return false;
    };
    // The words after the program must be exactly `mcp front-door serve`.
    let rest = &command[end + 1..];
    let mut after = rest.split_whitespace();
    if after.by_ref().take(3).collect::<Vec<_>>() != ["mcp", "front-door", "serve"] {
        return false;
    }
    let program = command[..end].trim();
    if program.contains(char::is_whitespace) && !Path::new(program).is_file() {
        return false;
    }
    Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("aethyme"))
}

/// Proves that what listens on `port` is this user's own front door: the
/// state file is private and ours, names this port and a pid above 1, that
/// process belongs to this user and runs `aethyme mcp front-door serve`, and
/// it owns every listener on the port (it starts in its own session, so its
/// pid is its process group). Only then may the token be sent to the port or
/// a signal sent to the pid. Returns the pid.
pub(super) fn verify_front_door(
    directory: &Path,
    port: u16,
    facts: &dyn Fn(u32) -> Option<(u32, String)>,
    listeners: &dyn Fn(u16, u32) -> Listeners,
) -> Result<u32, String> {
    let _span = crate::phase_telemetry::span("mcp_front_door_verify");
    let state = read_state(directory)?;
    if state.port != port {
        return Err("state_names_another_port".into());
    }
    let (uid, command) = facts(state.pid).ok_or_else(|| "recorded_process_gone".to_string())?;
    // SAFETY: geteuid has no arguments and cannot fail.
    if uid != unsafe { libc::geteuid() } {
        return Err("recorded_process_not_ours".into());
    }
    if !is_front_door_command(&command) {
        return Err("recorded_process_not_a_front_door".into());
    }
    match listeners(port, state.pid) {
        Listeners::Ours => Ok(state.pid),
        other => Err(other.reason().unwrap_or_else(|| "listener_not_ours".into())),
    }
}

fn verify_live(directory: &Path, port: u16) -> Result<u32, String> {
    verify_front_door(directory, port, &process_facts, &listen::check)
}

/// Whether anything accepts connections on the port (no data is sent).
fn port_is_held(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_secs(1),
    )
    .is_ok()
}

/// The authenticated status of the front door on `port`. The token is sent
/// only after [`verify_front_door`] proved who listens; `Err` says why not.
pub fn query_status(directory: &Path, port: u16, token: &str) -> Result<Value, String> {
    verify_live(directory, port)?;
    fetch_status(port, token).ok_or_else(|| "no_status_answer".to_string())
}

fn fetch_status(port: u16, token: &str) -> Option<Value> {
    let target = super::http::parse_url(&format!("http://127.0.0.1:{port}{STATUS_PATH}"))?;
    let mut response = super::http::request(
        &target,
        "GET",
        &[("Authorization", format!("Bearer {token}"))],
        None,
        Some(Duration::from_secs(3)),
    )
    .ok()?;
    if response.status != 200 {
        return None;
    }
    let mut bytes = Vec::new();
    io::Read::read_to_end(&mut response.body, &mut bytes).ok()?;
    let status: Value = serde_json::from_slice(&bytes).ok()?;
    (status.get("schema").and_then(Value::as_str) == Some(STATUS_SCHEMA)).then_some(status)
}

fn new_session() -> io::Result<()> {
    // SAFETY: runs between fork and exec; setsid is async-signal-safe.
    if unsafe { libc::setsid() } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn run_start(directory: &Path, port: Option<u16>, json: bool) -> u8 {
    let store = TokenStore::new(directory);
    let token = match store.load_or_create() {
        Ok(token) => token,
        Err(error) => {
            return report_error(
                json,
                "token_unusable",
                &format!("the front-door token is unusable: {error}"),
                exit_status::REFUSED,
            );
        }
    };
    let wanted = port
        .or_else(|| recorded_port(directory))
        .unwrap_or(DEFAULT_PORT);
    match query_status(directory, wanted, &token) {
        Ok(status) => return print_state(json, true, "already_running", &status),
        Err(reason) => {
            // Something answers on the port and is not provably our own front
            // door: never send it the token, never start a second one beside it.
            if port_is_held(wanted) {
                return report_error(
                    json,
                    "port_held_by_unverified_process",
                    &format!(
                        "127.0.0.1:{wanted} is held by a process that is not proven to be this \
                         user's front door ({reason}); nothing was sent to it and no front door \
                         was started. Free the port or pass --port"
                    ),
                    exit_status::REFUSED,
                );
            }
        }
    }
    let executable = match std::env::current_exe().and_then(|path| path.canonicalize()) {
        Ok(path) => path,
        Err(error) => {
            return report_error(
                json,
                "executable_unknown",
                &format!("{error}"),
                exit_status::ENVIRONMENT,
            );
        }
    };
    let log_directory = directory.join("front-door");
    let log = {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&log_directory)
            .and_then(|()| {
                crate::service::transport::private_coordination_file(
                    &log_directory.join("serve.log"),
                )
            })
    };
    let Ok(log) = log else {
        return report_error(
            json,
            "log_unusable",
            "cannot open the front-door log",
            exit_status::ENVIRONMENT,
        );
    };
    let mut command = Command::new(executable);
    command
        .args(["mcp", "front-door", "serve", "--port", &wanted.to_string()])
        .current_dir(directory)
        .env_clear()
        .envs(hub_client::hub_environment())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log);
    // SAFETY: `new_session` only calls setsid, which is async-signal-safe.
    unsafe {
        command.pre_exec(new_session);
    }
    let child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return report_error(
                json,
                "spawn_failed",
                &format!("{error}"),
                exit_status::ENVIRONMENT,
            );
        }
    };
    let wait = start_wait();
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        if let Ok(status) = query_status(directory, wanted, &token) {
            // The serve process runs on in its own session.
            drop(child);
            return print_state(json, true, "started", &status);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    stop_unanswered_child(child);
    report_error(
        json,
        "start_timeout",
        &format!(
            "the front door did not answer on port {wanted} within {} s (see {})",
            wait.as_secs(),
            log_directory.join("serve.log").display()
        ),
        exit_status::ENVIRONMENT,
    )
}

fn print_state(json: bool, running: bool, outcome: &str, status: &Value) -> u8 {
    if json {
        println!(
            "{}",
            json!({"schema": "aethyme.mcp-front-door/v1", "running": running, "outcome": outcome, "status": status})
        );
    } else {
        println!(
            "front door: {outcome}; pid {}, 127.0.0.1:{}, {} session(s)",
            status.get("pid").and_then(Value::as_u64).unwrap_or(0),
            status.get("port").and_then(Value::as_u64).unwrap_or(0),
            status.get("sessions").and_then(Value::as_u64).unwrap_or(0)
        );
        if let Some(servers) = status.get("servers").and_then(Value::as_array) {
            for server in servers {
                println!(
                    "  {} [{}] upstream running: {}, upstream authenticated: {}",
                    server.get("name").and_then(Value::as_str).unwrap_or("?"),
                    server.get("kind").and_then(Value::as_str).unwrap_or("?"),
                    server
                        .get("upstream_running")
                        .map_or("n/a".into(), ToString::to_string),
                    server
                        .get("upstream_authenticated")
                        .map_or("n/a".into(), ToString::to_string),
                );
            }
        }
        if let Some(counters) = status.get("counters") {
            println!("  counters: {counters}");
        }
        if let Some(warnings) = status.get("warnings").and_then(Value::as_array) {
            for warning in warnings.iter().filter_map(Value::as_str) {
                println!("  WARNING: {warning}");
            }
        }
    }
    exit_status::SUCCESS
}

fn run_status(directory: &Path, port: Option<u16>, json: bool) -> u8 {
    let store = TokenStore::new(directory);
    let port = port
        .or_else(|| recorded_port(directory))
        .unwrap_or(DEFAULT_PORT);
    let token = store.read();
    match token
        .ok()
        .and_then(|token| query_status(directory, port, &token).ok())
    {
        Some(status) => print_state(json, true, "running", &status),
        None => {
            if json {
                println!(
                    "{}",
                    json!({"schema": "aethyme.mcp-front-door/v1", "running": false, "port": port, "token_file": store.path()})
                );
            } else {
                println!(
                    "front door: not running on 127.0.0.1:{port} (start it with `aethyme mcp front-door start`)"
                );
            }
            exit_status::SUCCESS
        }
    }
}

pub(super) fn run_stop(directory: &Path, port: Option<u16>, json: bool) -> u8 {
    let port = port
        .or_else(|| recorded_port(directory))
        .unwrap_or(DEFAULT_PORT);
    // The pid comes from the private state file, never from a network reply,
    // and is signalled only after the checks in `verify_front_door`.
    let pid = match verify_live(directory, port)
        .and_then(|pid| libc::pid_t::try_from(pid).map_err(|_| "pid_out_of_range".to_string()))
    {
        Ok(pid) if pid > 1 => pid,
        Ok(_) => {
            return report_error(
                json,
                "not_running",
                "the recorded pid is not signalable; nothing was signalled",
                exit_status::REFUSED,
            );
        }
        Err(reason) => {
            return report_error(
                json,
                "not_running",
                &format!(
                    "no verified front door on 127.0.0.1:{port} ({reason}); nothing was signalled"
                ),
                exit_status::REFUSED,
            );
        }
    };
    // SAFETY: SIGTERM to the pid the private state file names, which was
    // just verified as this user's `aethyme mcp front-door serve` process
    // that owns the listener.
    let signalled = unsafe { libc::kill(pid, libc::SIGTERM) };
    if signalled != 0 {
        return report_error(
            json,
            "signal_failed",
            &format!("{}", io::Error::last_os_error()),
            exit_status::FAILED,
        );
    }
    if json {
        println!(
            "{}",
            json!({"schema": "aethyme.mcp-front-door/v1", "stopped": true, "pid": pid})
        );
    } else {
        println!("front door: sent SIGTERM to pid {pid}");
    }
    exit_status::SUCCESS
}
