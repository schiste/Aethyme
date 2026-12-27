use super::*;

/// Start (or restart) the upstream process, register its lease and record
/// it. Called with no lock held. A key whose upstream cannot be registered
/// as a host lease is not shared.
pub(super) fn start_process(hub: &Arc<Hub>, upstream: &Arc<Upstream>) -> Result<(), String> {
    if let Some(path) = &upstream.spec.http_path {
        return start_http_process(hub, upstream, path);
    }
    let spec = &upstream.spec;
    let log = open_upstream_log(hub, upstream)?;
    let mut command = Command::new(&spec.argv[0]);
    command
        .args(&spec.argv[1..])
        .current_dir(&spec.cwd)
        .env_clear()
        .envs(spec.env.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(log)
        .process_group(0);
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
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _killed = child.kill();
        let _reaped = child.wait();
        return Err("upstream_without_pipes".into());
    };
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
    let (writer, receiver) =
        Outbox::new(hub.config.upstream_queue, hub.config.upstream_queue_bytes);
    let written = Arc::clone(&writer.bytes);
    let installed = {
        let mut state = lock(&upstream.state);
        if state
            .phase
            .apply(ProcessEvent::Installed(Instant::now()))
            .is_err()
        {
            // Stopped (idle or unhealthy) while this one was starting.
            None
        } else {
            state.writer = Some(writer);
            state.pid = Some(pid);
            state.generation = generation;
            state.lease = lease.take();
            state.record = record.clone();
            if matches!(state.init, Init::NotStarted) && state.initialized_once {
                // A restart: initialize again, then announce list_changed.
                state.announce_on_ready = true;
                if let Err(reason) = send_initialize(&mut state) {
                    state.init = Init::Failed(reason);
                }
            }
            Some(())
        }
    };
    upstream.ready.notify_all();
    if installed.is_none() {
        send_signal(pid, libc::SIGKILL);
        let _reaped = child.wait();
        release_lease(lease.take());
        if let Some(record) = record {
            let _removed = fs::remove_file(record);
        }
        return Err("upstream_stopped".into());
    }
    let pending = PendingWaiter::new(child, upstream, generation);
    thread::Builder::new()
        .name("mcp-hub-upstream-writer".into())
        .spawn(move || {
            for bytes in receiver {
                let length = bytes.len();
                let failed = stdin
                    .write_all(&bytes)
                    .and_then(|()| stdin.flush())
                    .is_err();
                Outbox::written(&written, length);
                if failed {
                    break;
                }
            }
            // Dropping stdin ends the upstream's input.
        })
        .map_err(|error| format!("upstream_thread:{error}"))?;
    let reader_hub = Arc::clone(hub);
    let reader_upstream = Arc::clone(upstream);
    thread::Builder::new()
        .name("mcp-hub-upstream-reader".into())
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Ok(Some(line)) = read_message(&mut reader) {
                match serde_json::from_slice::<Value>(&line) {
                    Ok(message) => upstream_message(&reader_hub, &reader_upstream, message),
                    Err(_) => upstream_noise(&reader_hub, &reader_upstream, &line),
                }
            }
            let status = pending.take().wait();
            upstream_exited(&reader_hub, &reader_upstream, generation, status.ok());
        })
        .map_err(|error| format!("upstream_thread:{error}"))?;
    if lock(&upstream.state).announce_on_ready {
        // A restart's initialize gets the same deadline as an attach.
        let watch_hub = Arc::clone(hub);
        let watch_upstream = Arc::clone(upstream);
        let deadline = hub.config.init_timeout;
        let spawned = thread::Builder::new()
            .name("mcp-hub-reinitialize".into())
            .spawn(move || {
                thread::sleep(deadline);
                restart_initialize_failed(
                    &watch_hub,
                    &watch_upstream,
                    generation,
                    "initialize_timeout",
                );
            });
        crate::warn_unrecorded("watch an MCP upstream re-initialize", spawned);
    }
    hub.audit(upstream, "upstream_started", None);
    Ok(())
}
