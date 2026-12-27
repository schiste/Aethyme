use super::*;

/// Run the entry's HTTP server privately on a free loopback port and bridge
/// this process's stdio to it; the server stops when the bridge ends. Its
/// own stdout goes to stderr (stdout belongs to the protocol). Exits
/// `REFUSED` when the server cannot be trusted with the agent's traffic
/// (it listens off loopback, someone else holds the port, ownership cannot
/// be verified) and `ENVIRONMENT` when it never listens.
pub fn run_private(plan: &Plan, path: &str, auth: &HttpAuth) -> u8 {
    let port = match free_port() {
        Ok(port) => port,
        Err(error) => {
            eprintln!("aethyme mcp: {}: no free loopback port: {error}", plan.name);
            return crate::exit_status::ENVIRONMENT;
        }
    };
    let token = match auth {
        HttpAuth::None => None,
        HttpAuth::BearerEnv { .. } | HttpAuth::BearerFile { .. } => match new_token() {
            Ok(token) => Some(token),
            Err(error) => {
                eprintln!("aethyme mcp: {}: no random token: {error}", plan.name);
                return crate::exit_status::ENVIRONMENT;
            }
        },
    };
    // A private 0700 directory (removed on return) for a `bearer_file` token.
    let token_directory = match tempfile::Builder::new()
        .prefix("aethyme-mcp-token-")
        .tempdir()
    {
        Ok(directory) => directory,
        Err(error) => {
            eprintln!(
                "aethyme mcp: {}: no private token directory: {error}",
                plan.name
            );
            return crate::exit_status::ENVIRONMENT;
        }
    };
    let (extra_argv, token_env) =
        match deliver_token(auth, token.as_deref(), token_directory.path()) {
            Ok(delivery) => delivery,
            Err(error) => {
                eprintln!(
                    "aethyme mcp: {}: could not write the token: {error}",
                    plan.name
                );
                return crate::exit_status::ENVIRONMENT;
            }
        };
    let mut argv = with_port(&plan.resolution.argv, port);
    argv.extend(extra_argv);
    let stdout_to_stderr = io::stderr()
        .as_fd()
        .try_clone_to_owned()
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null());
    let mut command = std::process::Command::new(&argv[0]);
    command
        .args(&argv[1..])
        .current_dir(&plan.cwd)
        .env_clear()
        .envs(plan.environment.0.iter().cloned())
        .env(PORT_ENV, port.to_string())
        .env(super::super::caller::CONNECT_MARKER, &plan.name)
        .stdin(Stdio::null())
        .stdout(stdout_to_stderr)
        .stderr(Stdio::inherit())
        .process_group(0);
    if let Some((name, value)) = token_env {
        command.env(name, value);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            eprintln!(
                "aethyme mcp: {}: could not start {}: {error}",
                plan.name, argv[0]
            );
            return crate::exit_status::ENVIRONMENT;
        }
    };
    let started = Instant::now();
    let mut ready = wait_owned(port, child.id(), &mut child, LISTEN_TIMEOUT);
    if ready.is_ok() && token.is_some() {
        ready = match probe_token(port, path).refusal() {
            None => Ok(()),
            Some(reason) => Err(reason),
        };
    }
    let code = match ready {
        Ok(()) => {
            eprintln!(
                "aethyme mcp: {}: private HTTP server listening after {} ms",
                plan.name,
                started.elapsed().as_millis()
            );
            let ended = bridge(
                &url(port, path),
                BufReader::new(io::stdin()),
                stdout_output(),
                BridgeOptions::new(token),
            );
            if let Ended::SessionLost(reason) = &ended {
                eprintln!(
                    "aethyme mcp: {}: the HTTP session ended ({reason})",
                    plan.name
                );
            }
            ended.code()
        }
        Err(reason) => {
            eprintln!(
                "aethyme mcp: {}: the private HTTP server is not used ({reason})",
                plan.name
            );
            if reason == "listen_timeout" || reason.starts_with("exited_before_listening") {
                crate::exit_status::ENVIRONMENT
            } else {
                crate::exit_status::REFUSED
            }
        }
    };
    stop_child(&mut child);
    code
}

/// SIGTERM the child's process group, then SIGKILL if it lingers; reap it.
pub(crate) fn stop_child(child: &mut Child) {
    if let Ok(group) = libc::pid_t::try_from(child.id()) {
        // SAFETY: killpg takes no pointers; the group is our own child's
        // (process_group(0) at spawn) and the child is not yet reaped.
        let _signalled = unsafe { libc::killpg(group, libc::SIGTERM) };
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let _killed = child.kill();
    let _reaped = child.wait();
}
