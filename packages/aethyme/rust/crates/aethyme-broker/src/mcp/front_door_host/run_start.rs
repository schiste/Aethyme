use super::*;

pub(in super::super) fn run_start(directory: &Path, port: Option<u16>, json: bool) -> u8 {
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
