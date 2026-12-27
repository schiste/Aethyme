use super::*;

/// Start (or restart) an HTTP upstream on its port. It is ready once the
/// port accepts connections (see [`watch_listening`]); its exit is handled
/// like a stdio upstream's.
pub(super) fn start_http_process(
    hub: &Arc<Hub>,
    upstream: &Arc<Upstream>,
    path: &str,
) -> Result<(), String> {
    let spec = &upstream.spec;
    let log = open_upstream_log(hub, upstream)?;
    let output = log
        .try_clone()
        .map_err(|error| format!("upstream_log:{error}"))?;
    let known = lock(&upstream.state).port.or(hub.config.http_port);
    let port = match known {
        Some(port) => port,
        None => {
            let (port, lease) = allocate_port(hub, upstream)?;
            let mut state = lock(&upstream.state);
            state.port = Some(port);
            state.port_lease = lease;
            port
        }
    };
    // Someone else on the port would receive the agents' traffic.
    if !http::port_free(port) {
        return Err("port_busy".into());
    }
    let auth = spec.http_auth.clone().unwrap_or(HttpAuth::None);
    let token = match auth {
        HttpAuth::None => None,
        HttpAuth::BearerEnv { .. } | HttpAuth::BearerFile { .. } => Some(
            http::new_token().map_err(|error| format!("token_unavailable:{:?}", error.kind()))?,
        ),
    };
    let token_directory = fresh_token_directory(hub, upstream)
        .map_err(|error| format!("token_directory:{:?}", error.kind()))?;
    let (extra_argv, token_env) = http::deliver_token(&auth, token.as_deref(), &token_directory)
        .map_err(|error| format!("token_file:{:?}", error.kind()))?;
    let mut argv = http::with_port(&spec.argv, port);
    argv.extend(extra_argv);
    let mut command = Command::new(&argv[0]);
    command
        .args(&argv[1..])
        .current_dir(&spec.cwd)
        .env_clear()
        .envs(spec.env.iter().map(|(name, value)| (name, value)))
        .env(http::PORT_ENV, port.to_string())
        .stdin(Stdio::null())
        .stdout(output)
        .stderr(log)
        .process_group(0);
    if let Some((name, value)) = token_env {
        command.env(name, value);
    }
    let parent = libc::pid_t::try_from(std::process::id()).unwrap_or(0);
    // SAFETY: `upstream_child_setup` only calls async-signal-safe functions
    // and touches no state shared with the parent.
    unsafe {
        command.pre_exec(move || upstream_child_setup(parent));
    }
    let mut child = hub
        .spawner
        .spawn(command)
        .map_err(|error| format!("upstream_spawn_failed:{:?}", error.kind()))?;
    let pid = child.id();
    let generation = lock(&upstream.state).generation + 1;
    let mut lease = match register_lease(hub, upstream, pid, generation) {
        Ok(lease) => lease,
        Err(reason) => {
            send_signal(pid, libc::SIGKILL);
            let _reaped = child.wait();
            return Err(reason);
        }
    };
    let record = record_upstream(hub, upstream, pid, generation);
    let installed = {
        let mut state = lock(&upstream.state);
        if state
            .phase
            .apply(ProcessEvent::Installed(Instant::now()))
            .is_err()
        {
            false
        } else {
            state.pid = Some(pid);
            state.generation = generation;
            state.lease = lease.take();
            state.record = record.clone();
            state.init = Init::Pending;
            state.token = token;
            true
        }
    };
    upstream.ready.notify_all();
    if !installed {
        send_signal(pid, libc::SIGKILL);
        let _reaped = child.wait();
        release_lease(lease.take());
        if let Some(record) = record {
            let _removed = fs::remove_file(record);
        }
        return Err("upstream_stopped".into());
    }
    let pending = PendingWaiter::new(child, upstream, generation);
    let exit_hub = Arc::clone(hub);
    let exit_upstream = Arc::clone(upstream);
    thread::Builder::new()
        .name("mcp-hub-http-upstream".into())
        .spawn(move || {
            let status = pending.take().wait();
            upstream_exited(&exit_hub, &exit_upstream, generation, status.ok());
        })
        .map_err(|error| format!("upstream_thread:{error}"))?;
    let watch_hub = Arc::clone(hub);
    let watch_upstream = Arc::clone(upstream);
    let spawned = thread::Builder::new()
        .name("mcp-hub-http-listen".into())
        .spawn(move || watch_listening(&watch_hub, &watch_upstream, generation, port));
    crate::warn_unrecorded("watch an MCP HTTP upstream start", spawned);
    hub.audit(upstream, "upstream_started", Some(path));
    Ok(())
}
