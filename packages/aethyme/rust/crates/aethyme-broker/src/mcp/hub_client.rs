//! `connect`'s side of the hub: find or start the hub, attach, and bridge
//! the agent's stdio to the hub socket.
//!
//! Everything that can fail before the agent's first message is read ends in
//! [`Attach::Private`], and `connect` execs a private server as before (no
//! extra process). Once the `initialize` line has been read from stdin it
//! cannot be pushed back, so a later refusal (another protocol version, an
//! upstream that cannot be shared, no answer within the budget) ends in
//! [`Attach::Replay`]: `connect` then runs the private server as a child and
//! hands it that line followed by the rest of stdin.

use std::io::{self, BufReader, Read, Stdin, Write};
use std::os::unix::net::{SocketAddr, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::config::{HttpAuth, Scope};
use super::http::{BridgeOptions, Ended};
use super::hub::{HubPaths, build_identity};
use super::jsonrpc::{self, read_message};
use super::key::Plan;
use crate::file_lock::ExclusiveFileLock;
use crate::service::transport;

/// How long `connect` waits for a hub to answer before starting privately.
pub const ATTACH_BUDGET: Duration = Duration::from_secs(2);
/// How long the hub may take to answer the first `initialize` (it may start
/// the upstream server first).
pub const INITIALIZE_BUDGET: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(25);

/// How an attach ended.
pub enum Attach {
    /// The session ran through the hub and is over.
    Done(u8),
    /// Nothing was read from stdin: start a private server by exec.
    Private(String),
    /// The `initialize` line was read: run a private server as a child and
    /// replay it, then the rest of stdin.
    Replay {
        reason: String,
        consumed: Vec<u8>,
        input: BufReader<Stdin>,
    },
}

/// How `connect` names a server to a hub that resolves configuration itself
/// (the launchd hub): a name, the scope it expects and the checkout it works
/// in. Never a command: that hub refuses those.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByNameRoute {
    pub name: String,
    pub scope: Scope,
    pub repo_root: Option<PathBuf>,
    pub from_worktree: bool,
}

impl ByNameRoute {
    fn hello(&self) -> Value {
        let mut hello = json!({
            "hub": 1,
            "op": "attach_by_name",
            "build": build_identity(),
            "name": self.name,
            "scope": match self.scope {
                Scope::Host => "host",
                Scope::Repository => "repository",
            },
            "from_worktree": self.from_worktree,
        });
        if let Some(root) = &self.repo_root {
            hello["repo_root"] = json!(root);
        }
        hello
    }
}

/// `<host state>/mcp/hub`, canonical.
pub fn hub_directory() -> Option<PathBuf> {
    let directory = super::host_directory()?.join("hub");
    create_private_directory(&directory).ok()?;
    directory.canonicalize().ok()
}

fn create_private_directory(directory: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))
}

fn remaining(deadline: Instant) -> Duration {
    deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(1))
}

/// The environment the hub gets: what it needs to find its state and run
/// tools, not the agent's whole environment.
pub fn hub_environment() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    std::env::vars_os()
        .filter(|(name, _)| {
            name.to_str().is_some_and(|name| {
                matches!(
                    name,
                    "PATH"
                        | "HOME"
                        | "USER"
                        | "LOGNAME"
                        | "TMPDIR"
                        | "LANG"
                        | "LC_ALL"
                        | "AETHYME_HOST_STATE_DIR"
                        | "AETHYME_HOST_CACHE_DIR"
                ) || name.starts_with("XDG_")
                    || name.starts_with("LC_")
            })
        })
        .collect()
}

/// Runs in the hub between fork and exec: a new session, detached from the
/// agent's terminal and process group.
fn new_session() -> io::Result<()> {
    // SAFETY: called in the forked child before exec; setsid is
    // async-signal-safe and takes no pointers.
    if unsafe { libc::setsid() } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// `aethyme mcp hub launch <directory>`: start `hub serve` in its own
/// session and return without waiting for it.
pub fn launch(directory: &Path) -> io::Result<()> {
    let paths = HubPaths::new(directory);
    let executable = std::env::current_exe()?.canonicalize()?;
    let log = transport::private_coordination_file(&paths.log)?;
    let mut command = Command::new(executable);
    command
        .args(["mcp", "hub", "serve"])
        .arg(directory)
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log);
    // SAFETY: `new_session` only calls setsid, which is async-signal-safe.
    unsafe {
        command.pre_exec(new_session);
    }
    command.spawn().map(drop)
}

/// Connect to this build's hub, starting it when nobody answers.
fn connect_or_start(paths: &HubPaths, deadline: Instant) -> Result<UnixStream, String> {
    match UnixStream::connect(&paths.socket) {
        Ok(stream) => return Ok(stream),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) => {}
        Err(error) => return Err(format!("hub_unreachable:{:?}", error.kind())),
    }
    let lock_file = transport::private_coordination_file(&paths.startup_lock)
        .map_err(|_| "hub_start_lock_unusable".to_string())?;
    let _claim = loop {
        if let Ok(stream) = UnixStream::connect(&paths.socket) {
            return Ok(stream);
        }
        let clone = lock_file
            .try_clone()
            .map_err(|_| "hub_start_lock_unusable".to_string())?;
        if let Some(claim) = ExclusiveFileLock::try_acquire(clone)
            .map_err(|_| "hub_start_lock_unusable".to_string())?
        {
            break claim;
        }
        if Instant::now() >= deadline {
            return Err("hub_start_busy".into());
        }
        thread::sleep(POLL);
    };
    // Someone may have started it while we waited for the claim.
    if let Ok(stream) = UnixStream::connect(&paths.socket) {
        return Ok(stream);
    }
    let executable = std::env::current_exe()
        .and_then(|path| path.canonicalize())
        .map_err(|_| "hub_executable_unknown".to_string())?;
    // `hub launch` starts the hub in its own session and exits at once, so
    // the hub is never a child of this process (which may exec a server).
    // This starts a hub that takes commands from its clients, so it runs in
    // this agent's environment. The launchd agent is used only by name (see
    // `open_by_name`): a hub outside the agent's sandbox must not run
    // commands a client sends.
    let mut launcher = Command::new(&executable);
    launcher
        .args(["mcp", "hub", "launch"])
        .arg(&paths.directory)
        .current_dir(&paths.directory)
        .env_clear()
        .envs(hub_environment())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let launched = launcher
        .status()
        .map_err(|_| "hub_spawn_failed".to_string())?;
    if !launched.success() {
        return Err("hub_launch_failed".into());
    }
    wait_for_socket(paths, deadline)
}

fn wait_for_socket(paths: &HubPaths, deadline: Instant) -> Result<UnixStream, String> {
    loop {
        match UnixStream::connect(&paths.socket) {
            Ok(stream) => return Ok(stream),
            Err(_) if Instant::now() < deadline => thread::sleep(POLL),
            Err(_) => return Err("hub_start_timeout".into()),
        }
    }
}

/// Send one line and read one line back, within `timeout`.
fn exchange(stream: &mut UnixStream, line: &Value, timeout: Duration) -> io::Result<Option<Value>> {
    stream.set_read_timeout(Some(timeout))?;
    stream.write_all(&jsonrpc::encode(line))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let Some(reply) = read_message(&mut reader)? else {
        return Ok(None);
    };
    Ok(serde_json::from_slice(&reply).ok())
}

/// The hub's status, when one of this build is running and willing to give
/// it: a hub refuses the status of a peer it would not serve (`ok: false`).
/// Never starts a hub.
pub fn query_status() -> Option<Value> {
    let directory = hub_directory()?;
    let paths = HubPaths::new(&directory);
    let mut stream = UnixStream::connect(&paths.socket).ok()?;
    let reply = exchange(
        &mut stream,
        &json!({"hub": 1, "op": "status"}),
        Duration::from_secs(2),
    )
    .ok()??;
    (reply.get("ok") != Some(&Value::Bool(false))).then_some(reply)
}

/// Send `hello` on `stream` and read the hub's answer: the stream (and its
/// reader) once the hub accepted, or why not.
fn send_hello(
    mut stream: UnixStream,
    hello: &Value,
    deadline: Instant,
) -> Result<(UnixStream, BufReader<UnixStream>), String> {
    let mut hub_reader = stream
        .try_clone()
        .map(BufReader::new)
        .map_err(|_| "hub_socket_unusable")?;
    let accepted = stream
        .set_read_timeout(Some(remaining(deadline)))
        .and_then(|()| stream.write_all(&jsonrpc::encode(hello)))
        .and_then(|()| read_message(&mut hub_reader));
    let reply: Option<Value> = match accepted {
        Ok(Some(line)) => serde_json::from_slice(&line).ok(),
        _ => None,
    };
    match reply {
        Some(reply) if reply.get("ok") == Some(&Value::Bool(true)) => Ok((stream, hub_reader)),
        Some(reply) => Err(reply
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("refused")
            .to_string()),
        None => Err("hub_no_answer".into()),
    }
}

/// How an attach by name ended without a session.
enum ByNameFailure {
    /// The socket is held by a hub that takes commands (or there is no
    /// launchd hub to start): attach the old way.
    Unsupported,
    /// Refused or unreachable: run the server privately.
    Refused(String),
}

/// Attach by name to the launchd hub, starting it through launchd when
/// nobody answers. Only a hub run by this user is spoken to, and it is sent
/// no command.
fn open_by_name(
    paths: &HubPaths,
    route: &ByNameRoute,
    deadline: Instant,
) -> Result<(UnixStream, BufReader<UnixStream>), ByNameFailure> {
    let _span = crate::phase_telemetry::span("mcp_connect_attach_by_name");
    let stream = match UnixStream::connect(&paths.socket) {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            if !super::hub_service::start(&paths.directory) {
                return Err(ByNameFailure::Unsupported);
            }
            wait_for_socket(paths, deadline).map_err(ByNameFailure::Refused)?
        }
        Err(error) => {
            return Err(ByNameFailure::Refused(format!(
                "hub_unreachable:{:?}",
                error.kind()
            )));
        }
    };
    if super::hub::peer_uid(&stream).ok() != Some(transport::owner()) {
        return Err(ByNameFailure::Refused("hub_peer_mismatch".into()));
    }
    send_hello(stream, &route.hello(), deadline).map_err(|reason| {
        if reason == "by_name_unsupported" {
            ByNameFailure::Unsupported
        } else {
            ByNameFailure::Refused(reason)
        }
    })
}

/// Find or start the hub and send the attach hello (`http_path` for an
/// HTTP server); the stream once the hub accepted, or why not. With a
/// `route` and an installed, current launchd agent the hub is asked by name
/// first (it resolves trusted configuration itself); a hub that takes
/// commands instead is attached to as before.
pub(crate) fn open_attach(
    plan: &Plan,
    budget: Duration,
    http: Option<(&str, &HttpAuth)>,
    route: Option<&ByNameRoute>,
) -> Result<(UnixStream, BufReader<UnixStream>), String> {
    let deadline = Instant::now() + budget;
    let directory = hub_directory().ok_or("hub_directory_unusable")?;
    let paths = HubPaths::new(&directory);
    if SocketAddr::from_pathname(&paths.socket).is_err() {
        return Err("socket_path_too_long".into());
    }
    // Marks any hub (of any build) recorded, even if that hub has exited.
    if let Some(reason) = super::hub::unhealthy_reason(&directory, &plan.key) {
        return Err(format!("unhealthy:{reason}"));
    }
    if let Some(route) = route
        && super::hub_service::service_ready(&directory)
    {
        match open_by_name(&paths, route, deadline) {
            Ok(opened) => return Ok(opened),
            Err(ByNameFailure::Refused(reason)) => return Err(reason),
            Err(ByNameFailure::Unsupported) => {}
        }
    }
    let mut environment = Vec::new();
    for (name, value) in &plan.environment.0 {
        match (name.to_str(), value.to_str()) {
            (Some(name), Some(value)) => environment.push(json!([name, value])),
            _ => return Err("non_utf8_environment".into()),
        }
    }
    let stream = connect_or_start(&paths, deadline)?;
    // Argv and environment go only to a hub run by this user.
    if super::hub::peer_uid(&stream).ok() != Some(transport::owner()) {
        return Err("hub_peer_mismatch".into());
    }
    let mut hello = json!({
        "hub": 1,
        "op": "attach",
        "build": build_identity(),
        "key": plan.key,
        "name": plan.name,
        "argv": plan.resolution.argv,
        "cwd": plan.cwd,
        "env": environment,
    });
    if let Some((path, auth)) = http {
        hello["transport"] = json!("http");
        hello["path"] = json!(path);
        hello["auth"] = json!(auth);
    }
    send_hello(stream, &hello, deadline)
}

/// How an HTTP attach ended.
pub enum HttpAttach {
    /// The agent's session ran against the shared server and is over.
    Done(Ended),
    /// Nothing was read from stdin: run the server privately.
    Private(String),
}

/// Attach to the shared HTTP server for `plan` and bridge this process's
/// stdio to it, as one HTTP session of its own. The hub connection stays
/// open meanwhile (it keeps the server up); if the hub closes it, the
/// server is gone and this process ends.
pub fn attach_http(
    plan: &Plan,
    http_path: &str,
    auth: &HttpAuth,
    budget: Duration,
    route: Option<&ByNameRoute>,
) -> HttpAttach {
    let (stream, mut hub_reader) = match open_attach(plan, budget, Some((http_path, auth)), route) {
        Ok(opened) => opened,
        Err(reason) => return HttpAttach::Private(reason),
    };
    // The hub waits up to its own listen deadline before answering.
    let answered = stream
        .set_read_timeout(Some(INITIALIZE_BUDGET + Duration::from_secs(5)))
        .and_then(|()| read_message(&mut hub_reader));
    let control: Option<Value> = match answered {
        Ok(Some(line)) => serde_json::from_slice(&line).ok(),
        _ => None,
    };
    let Some(control) = control else {
        return HttpAttach::Private("no_ready_answer".into());
    };
    if control.get("aethyme_hub").and_then(Value::as_str) != Some("ready") {
        let reason = control
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("refused");
        return HttpAttach::Private(reason.to_string());
    }
    let Some(url) = control
        .get("url")
        .and_then(Value::as_str)
        .filter(|url| super::http::parse_url(url).is_some())
        .map(str::to_string)
    else {
        return HttpAttach::Private("invalid_url".into());
    };
    let token = control
        .get("token")
        .and_then(Value::as_str)
        .map(str::to_string);
    if !matches!(auth, HttpAuth::None) && token.is_none() {
        return HttpAttach::Private("token_missing".into());
    }
    if stream.set_read_timeout(None).is_err() {
        return HttpAttach::Private("hub_socket_unusable".into());
    }
    let options = BridgeOptions::new(token);
    // The hub closes this connection when the server stops or restarts:
    // the session is then gone, and the bridge ends.
    let stop = Arc::clone(&options.stop);
    let watch = thread::Builder::new()
        .name("mcp-connect-hub-watch".into())
        .spawn(move || {
            let _drained = io::copy(&mut hub_reader, &mut io::sink());
            stop.store(true, Ordering::Release);
        });
    if watch.is_err() {
        return HttpAttach::Private("hub_watch_unavailable".into());
    }
    let ended = super::http::bridge(
        &url,
        BufReader::new(io::stdin()),
        super::http::stdout_output(),
        options,
    );
    if let Ended::SessionLost(reason) = &ended {
        eprintln!(
            "aethyme mcp: {}: the shared HTTP session ended ({reason})",
            plan.name
        );
    }
    drop(stream);
    HttpAttach::Done(ended)
}

/// Attach this agent to the hub for `plan` and bridge until it leaves.
pub fn attach(plan: &Plan, budget: Duration, route: Option<&ByNameRoute>) -> Attach {
    let (mut stream, mut hub_reader) = match open_attach(plan, budget, None, route) {
        Ok(opened) => opened,
        Err(reason) => return Attach::Private(reason),
    };

    // The agent's first message is its initialize.
    let mut input = BufReader::new(io::stdin());
    let first = match read_message(&mut input) {
        Ok(Some(first)) => first,
        Ok(None) | Err(_) => return Attach::Done(0),
    };
    let mut line = first.clone();
    line.push(b'\n');
    let answered = stream
        .set_read_timeout(Some(INITIALIZE_BUDGET))
        .and_then(|()| stream.write_all(&line))
        .and_then(|()| read_message(&mut hub_reader));
    let reply = match answered {
        Ok(Some(reply)) => reply,
        _ => {
            return Attach::Replay {
                reason: "no_initialize_answer".into(),
                consumed: first,
                input,
            };
        }
    };
    if let Ok(control) = serde_json::from_slice::<Value>(&reply)
        && let Some(kind) = control.get("aethyme_hub").and_then(Value::as_str)
    {
        let reason = control
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or(kind)
            .to_string();
        return Attach::Replay {
            reason,
            consumed: first,
            input,
        };
    }
    if stream.set_read_timeout(None).is_err() {
        return Attach::Done(1);
    }
    let mut stdout = io::stdout();
    if stdout
        .write_all(&reply)
        .and_then(|()| stdout.write_all(b"\n"))
        .and_then(|()| stdout.flush())
        .is_err()
    {
        return Attach::Done(1);
    }
    // Bridge: stdin -> hub on a thread, hub -> stdout here. When the agent
    // closes stdin the hub sees the end and closes; when the hub closes, the
    // session is over.
    let Ok(mut to_hub) = stream.try_clone() else {
        return Attach::Done(1);
    };
    let pump = thread::Builder::new()
        .name("mcp-connect-stdin".into())
        .spawn(move || {
            let _copied = io::copy(&mut input, &mut to_hub);
            let _closed = to_hub.shutdown(std::net::Shutdown::Write);
        });
    if pump.is_err() {
        return Attach::Done(1);
    }
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        match hub_reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                if stdout
                    .write_all(&buffer[..read])
                    .and_then(|()| stdout.flush())
                    .is_err()
                {
                    break;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    Attach::Done(0)
}

/// Run the private server as a child, replaying the consumed `initialize`
/// line, then the rest of stdin. Its stdout and stderr are this process's.
pub fn replay_private(plan: &Plan, consumed: &[u8], mut input: BufReader<Stdin>) -> u8 {
    let mut command = super::connect::server_command(plan);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            eprintln!(
                "aethyme mcp: {}: could not start {}: {error}",
                plan.name, plan.resolution.argv[0]
            );
            return crate::exit_status::ENVIRONMENT;
        }
    };
    let Some(mut stdin) = child.stdin.take() else {
        return crate::exit_status::ENVIRONMENT;
    };
    let mut first = consumed.to_vec();
    first.push(b'\n');
    let pump = thread::Builder::new()
        .name("mcp-connect-replay".into())
        .spawn(move || {
            if stdin.write_all(&first).is_ok() {
                let _copied = io::copy(&mut input, &mut stdin);
            }
        });
    crate::warn_unrecorded("feed the private MCP server", pump);
    match child.wait() {
        Ok(status) => status
            .code()
            .and_then(|code| u8::try_from(code).ok())
            .unwrap_or(crate::exit_status::FAILED),
        Err(_) => crate::exit_status::FAILED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::hub_trust::ByName;

    #[test]
    fn the_by_name_hello_names_a_server_and_carries_no_command() {
        let route = ByNameRoute {
            name: "mordor".into(),
            scope: Scope::Repository,
            repo_root: Some(PathBuf::from("/work/repo")),
            from_worktree: true,
        };
        let hello = route.hello();
        let fields: Vec<&str> = hello
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        for forbidden in ["argv", "cwd", "env", "key", "path", "auth", "transport"] {
            assert!(!fields.contains(&forbidden), "{forbidden} in {hello}");
        }
        // The hub's parser takes exactly what the client sends.
        let parsed = ByName::from_hello(&hello).unwrap();
        assert_eq!(parsed.name, "mordor");
        assert_eq!(parsed.scope, Some(Scope::Repository));
        assert_eq!(parsed.repo_root, Some(PathBuf::from("/work/repo")));
        assert!(parsed.from_worktree);
        let bare = ByNameRoute {
            repo_root: None,
            scope: Scope::Host,
            ..route
        };
        assert!(bare.hello().get("repo_root").is_none());
    }
}
