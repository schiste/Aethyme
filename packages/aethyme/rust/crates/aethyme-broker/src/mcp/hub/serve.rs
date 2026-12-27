use super::*;

/// Run a hub until it has been empty for its grace period. Returns when it
/// stops; refuses when another hub of this build owns the directory.
pub fn serve(config: HubConfig) -> io::Result<()> {
    let paths = config.paths.clone();
    transport::private_directory(&paths.directory)?;
    let lock_file = transport::private_coordination_file(&paths.lock)?;
    let _singleton = ExclusiveFileLock::try_acquire(lock_file)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::AddrInUse,
            "an MCP hub of this build already owns this directory",
        )
    })?;
    // Before any thread starts (the spawner and the reaper included).
    let signals = if config.handle_signals {
        Some(block_termination_signals()?)
    } else {
        None
    };
    // Upstreams dead hubs of any build left behind, and their token files.
    sweep_token_directories(&paths.directory);
    let reaped = reap_recorded_upstreams(&paths.directory);
    if reaped.leader_gone > 0 || reaped.owner_unknown > 0 {
        eprintln!(
            "aethyme mcp hub: left {} recorded upstream group(s) whose owner could not be judged \
             and {} whose leader is gone",
            reaped.owner_unknown, reaped.leader_gone
        );
    }
    match fs::symlink_metadata(&paths.socket) {
        Ok(metadata)
            if metadata.file_type().is_socket() && metadata.uid() == transport::owner() =>
        {
            match UnixStream::connect(&paths.socket) {
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrInUse,
                        "an MCP hub socket is live",
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
                    fs::remove_file(&paths.socket)?;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the MCP hub socket path is not an owned socket",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = UnixListener::bind(&paths.socket)?;
    fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600))?;
    let socket_identity =
        fs::symlink_metadata(&paths.socket).map(|metadata| (metadata.dev(), metadata.ino()))?;
    fs::write(&paths.pid, format!("{}\n", std::process::id()))?;

    let hub = Arc::new(Hub {
        config,
        state: Mutex::new(HubState {
            upstreams: HashMap::new(),
            unhealthy: {
                // Marks persisted by earlier hubs.
                let now_ms = telemetry::now_ms();
                let now = Instant::now();
                read_unhealthy(&paths.directory)
                    .into_iter()
                    .filter_map(|(key, mark)| {
                        let left = unhealthy_left(mark.until_ms, now_ms)?;
                        Some((key, (now + left, mark.reason)))
                    })
                    .collect()
            },
            crashes: HashMap::new(),
            counters: BTreeMap::new(),
            attaching: 0,
            ever_attached: false,
            last_activity: Instant::now(),
            stopping: false,
            http_unverifiable: None,
            refusals: BTreeMap::new(),
        }),
        wake: Condvar::new(),
        next_client: AtomicU64::new(1),
        connections: AtomicUsize::new(0),
        spawner: Spawner::start()?,
        started: process_start(std::process::id()).unwrap_or_default(),
    });
    if let Some(set) = signals {
        spawn_signal_thread(&hub, set)?;
    }
    let lifecycle_hub = Arc::clone(&hub);
    thread::Builder::new()
        .name("mcp-hub-lifecycle".into())
        .spawn(move || lifecycle(&lifecycle_hub))?;

    listener.set_nonblocking(true)?;
    let listener_fd = std::os::fd::AsRawFd::as_raw_fd(&listener);
    loop {
        if lock(&hub.state).stopping {
            break;
        }
        match wait_readable(listener_fd, hub.config.state_check_every) {
            Ok(true) => {}
            Ok(false) => {
                if socket_lost(&paths.socket, socket_identity) {
                    stop_for_lost_state(&hub);
                    break;
                }
                continue;
            }
            Err(_) => {
                thread::sleep(Duration::from_millis(100));
                continue;
            }
        }
        let Ok((stream, _)) = listener.accept() else {
            thread::sleep(super::super::open_files::ACCEPT_RETRY);
            continue;
        };
        // Accepted sockets may inherit the listener's non-blocking mode.
        if stream.set_nonblocking(false).is_err() {
            continue;
        }
        if lock(&hub.state).stopping {
            break;
        }
        // Same user only, on every connection.
        if peer_uid(&stream).ok() != Some(transport::owner()) {
            continue;
        }
        let connection_hub = Arc::clone(&hub);
        let spawned = thread::Builder::new()
            .name("mcp-hub-client".into())
            .spawn(move || handle_connection(&connection_hub, stream));
        crate::warn_unrecorded("start an MCP hub connection thread", spawned);
    }

    // Remove only the socket this hub bound.
    if fs::symlink_metadata(&paths.socket)
        .is_ok_and(|metadata| (metadata.dev(), metadata.ino()) == socket_identity)
    {
        crate::warn_unrecorded("remove the MCP hub socket", fs::remove_file(&paths.socket));
    }
    crate::warn_unrecorded("remove the MCP hub pid file", fs::remove_file(&paths.pid));
    Ok(())
}
