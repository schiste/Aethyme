//! The accept loop of the daemon.

use super::*;

/// Run the daemon for `config.repo` until idle timeout or `shutdown` request.
///
/// Returns when the listen loop exits cleanly (idle, shutdown, or socket
/// error). Redb open/read errors are returned immediately without ever
/// opening the socket.
pub fn serve_forever(config: DaemonConfig) -> Result<(), String> {
    let socket_path = socket_path_for(&config.repo);
    if let Some(parent) = socket_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create socket dir {}: {}", parent.display(), e))?;
    }
    if socket_path.exists() {
        // Stale socket from a previous daemon — try connecting; if connection
        // fails, the previous daemon is gone and we can safely unlink.
        match UnixStream::connect(&socket_path) {
            Ok(_) => {
                return Err(format!(
                    "engine daemon already running at {}",
                    socket_path.display()
                ));
            }
            Err(_) => {
                let _ = std::fs::remove_file(&socket_path);
            }
        }
    }

    eprintln!(
        "aethyme-engine-daemon: opening redb graph store for {} ...",
        config.repo.display()
    );
    let open_started = Instant::now();
    let store = open_daemon_store(&config.repo)?;
    let overview = store
        .overview_v2(OverviewV2Limits::default())
        .map_err(|e| format!("overview_v2: {e}"))?;
    let file_count = overview
        .repo
        .as_ref()
        .map(|repo| repo.file_count)
        .unwrap_or(0);
    let function_sample_count = overview.functions.len();
    drop(store);
    eprintln!(
        "aethyme-engine-daemon: redb ready ({} files, {} sampled functions, open {:?})",
        file_count,
        function_sample_count,
        open_started.elapsed()
    );

    let state = Arc::new(Mutex::new(DaemonState {
        repo: config.repo.clone(),
        last_activity: Instant::now(),
    }));

    let listener = UnixListener::bind(&socket_path)
        .map_err(|e| format!("bind {}: {}", socket_path.display(), e))?;
    listener
        .set_nonblocking(false)
        .map_err(|e| format!("set_nonblocking: {e}"))?;
    eprintln!(
        "aethyme-engine-daemon: listening on {} (idle timeout {:?})",
        socket_path.display(),
        config.idle_timeout
    );

    let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));

    // Idle-watcher thread: shuts the daemon down after inactivity. We wake
    // up periodically rather than blocking on a long sleep so SIGTERM-driven
    // shutdown is responsive.
    {
        let state = Arc::clone(&state);
        let shutdown = Arc::clone(&shutdown);
        let socket_path = socket_path.clone();
        let idle_timeout = config.idle_timeout;
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(15));
                if shutdown.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let idle = {
                    let s = state.lock().expect("daemon state lock poisoned");
                    s.last_activity.elapsed()
                };
                if idle >= idle_timeout {
                    eprintln!("aethyme-engine-daemon: idle for {:?}, shutting down", idle);
                    shutdown.store(true, std::sync::atomic::Ordering::Relaxed);
                    // Wake the accept() blocking call by connecting to ourself.
                    let _ = UnixStream::connect(&socket_path);
                    break;
                }
            }
        });
    }

    for incoming in listener.incoming() {
        if shutdown.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        let stream = match incoming {
            Ok(s) => s,
            Err(e) => {
                eprintln!("aethyme-engine-daemon: accept error: {e}");
                continue;
            }
        };
        let request_shutdown = handle_request(stream, &state);
        if request_shutdown {
            shutdown.store(true, std::sync::atomic::Ordering::Relaxed);
            break;
        }
    }

    let _ = std::fs::remove_file(&socket_path);
    eprintln!("aethyme-engine-daemon: stopped");
    Ok(())
}
