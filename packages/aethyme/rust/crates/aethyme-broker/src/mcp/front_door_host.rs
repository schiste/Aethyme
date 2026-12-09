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
//! - A shared **http** server (Playwright with `--isolated`) is run by the
//!   front door itself ([`ManagedProcess`]): argv from the entry with
//!   `{port}` replaced by a free loopback port, in its own process group,
//!   listener ownership verified, stopped after an idle period.
//!
//! Commands: `serve` (foreground), `start` (idempotent, detached, on
//! demand), `status`, `stop`, `token path|rotate`.

use std::ffi::OsString;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::checkouts::GitCheckouts;
use super::config::{self, HttpAuth, Mode, Sources, Transport};
use super::front_door::{
    DEFAULT_PORT, FrontDoor, FrontDoorConfig, HttpUpstream, STATE_FILE, STATUS_PATH, STATUS_SCHEMA,
    ServerLaunch, StdioChannel, StdioConnector, StopHandle, TOKEN_ENV, TokenStore,
    TrustedServerResolver, UpstreamAddr,
};
use super::hub_client;
use super::jsonrpc::read_message;
use super::key::{self, Caller, Plan};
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
        match entry.transport {
            Transport::Stdio => Ok(Some(ServerLaunch::Stdio(Arc::new(HubConnector { plan })))),
            Transport::Http => {
                let process = ManagedProcess::new(
                    &plan,
                    entry
                        .http_path
                        .clone()
                        .unwrap_or_else(|| super::http::DEFAULT_PATH.to_string()),
                    entry.http_auth.clone().unwrap_or(HttpAuth::None),
                    self.mcp_directory.join("front-door"),
                );
                Ok(Some(ServerLaunch::Http {
                    identity: plan.key.clone(),
                    upstream: Arc::new(process),
                }))
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Stdio: through the hub

/// One hub attachment per HTTP session.
pub struct HubConnector {
    plan: Plan,
}

impl StdioConnector for HubConnector {
    fn connect(&self, initialize: &[u8]) -> Result<(StdioChannel, Vec<u8>), String> {
        let (stream, mut reader) = hub_client::open_attach(&self.plan, ATTACH_BUDGET, None)?;
        let mut line = initialize.to_vec();
        line.push(b'\n');
        stream
            .set_read_timeout(Some(hub_client::INITIALIZE_BUDGET))
            .and_then(|()| {
                let mut writer = &stream;
                writer.write_all(&line)
            })
            .map_err(|error| format!("hub_write:{:?}", error.kind()))?;
        let reply = match read_message(&mut reader) {
            Ok(Some(reply)) => reply,
            _ => return Err("no_initialize_answer".into()),
        };
        if let Ok(control) = serde_json::from_slice::<Value>(&reply)
            && let Some(kind) = control.get("aethyme_hub").and_then(Value::as_str)
        {
            return Err(control
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or(kind)
                .to_string());
        }
        stream
            .set_read_timeout(None)
            .map_err(|_| "hub_socket_unusable".to_string())?;
        Ok((
            StdioChannel {
                writer: Box::new(stream),
                reader: Box::new(reader),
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
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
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

fn recorded_port(directory: &Path) -> Option<(u32, u16)> {
    let text = std::fs::read_to_string(directory.join(STATE_FILE)).ok()?;
    let state: Value = serde_json::from_str(&text).ok()?;
    Some((
        u32::try_from(state.get("pid")?.as_u64()?).ok()?,
        u16::try_from(state.get("port")?.as_u64()?).ok()?,
    ))
}

/// The authenticated status of the front door on `port`, when one answers.
pub fn query_status(port: u16, token: &str) -> Option<Value> {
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

fn run_start(directory: &Path, port: Option<u16>, json: bool) -> u8 {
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
        .or_else(|| recorded_port(directory).map(|(_, port)| port))
        .unwrap_or(DEFAULT_PORT);
    if let Some(status) = query_status(wanted, &token) {
        return print_state(json, true, "already_running", &status);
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
    let deadline = Instant::now() + START_WAIT;
    while Instant::now() < deadline {
        if let Some(status) = query_status(wanted, &token) {
            // The serve process runs on in its own session.
            drop(child);
            return print_state(json, true, "started", &status);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    report_error(
        json,
        "start_timeout",
        &format!(
            "the front door did not answer on port {wanted} within {} s (see {})",
            START_WAIT.as_secs(),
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
    }
    exit_status::SUCCESS
}

fn run_status(directory: &Path, port: Option<u16>, json: bool) -> u8 {
    let store = TokenStore::new(directory);
    let port = port
        .or_else(|| recorded_port(directory).map(|(_, port)| port))
        .unwrap_or(DEFAULT_PORT);
    let token = store.read();
    match token.ok().and_then(|token| query_status(port, &token)) {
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

fn run_stop(directory: &Path, port: Option<u16>, json: bool) -> u8 {
    let store = TokenStore::new(directory);
    let port = port
        .or_else(|| recorded_port(directory).map(|(_, port)| port))
        .unwrap_or(DEFAULT_PORT);
    let status = store
        .read()
        .ok()
        .and_then(|token| query_status(port, &token));
    let Some(pid) = status
        .as_ref()
        .and_then(|status| status.get("pid"))
        .and_then(Value::as_u64)
        .and_then(|pid| libc::pid_t::try_from(pid).ok())
    else {
        return report_error(
            json,
            "not_running",
            &format!("no front door answers on 127.0.0.1:{port}; nothing was signalled"),
            exit_status::REFUSED,
        );
    };
    // SAFETY: SIGTERM to the pid the front door itself reported over its
    // authenticated status endpoint.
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
