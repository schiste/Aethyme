use super::*;

pub(super) fn run_serve(directory: &Path, port: Option<u16>) -> u8 {
    super::super::open_files::raise_limit();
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
