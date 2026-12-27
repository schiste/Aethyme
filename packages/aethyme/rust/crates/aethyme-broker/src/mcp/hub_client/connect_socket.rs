use super::*;

/// Connect to this build's hub, starting it when nobody answers.
pub(super) fn connect_or_start(paths: &HubPaths, deadline: Instant) -> Result<UnixStream, String> {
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

pub(super) fn wait_for_socket(paths: &HubPaths, deadline: Instant) -> Result<UnixStream, String> {
    loop {
        match UnixStream::connect(&paths.socket) {
            Ok(stream) => return Ok(stream),
            Err(_) if Instant::now() < deadline => thread::sleep(POLL),
            Err(_) => return Err("hub_start_timeout".into()),
        }
    }
}

/// Send one line and read one line back, within `timeout`.
pub(super) fn exchange(
    stream: &mut UnixStream,
    line: &Value,
    timeout: Duration,
) -> io::Result<Option<Value>> {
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
