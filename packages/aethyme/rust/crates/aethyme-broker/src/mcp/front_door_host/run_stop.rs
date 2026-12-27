use super::*;

pub(in super::super) fn run_stop(directory: &Path, port: Option<u16>, json: bool) -> u8 {
    let port = port
        .or_else(|| recorded_port(directory))
        .unwrap_or(DEFAULT_PORT);
    // The pid comes from the private state file, never from a network reply,
    // and is signalled only after the checks in `verify_front_door`.
    let pid = match verify_live(directory, port)
        .and_then(|pid| libc::pid_t::try_from(pid).map_err(|_| "pid_out_of_range".to_string()))
    {
        Ok(pid) if pid > 1 => pid,
        Ok(_) => {
            return report_error(
                json,
                "not_running",
                "the recorded pid is not signalable; nothing was signalled",
                exit_status::REFUSED,
            );
        }
        Err(reason) => {
            return report_error(
                json,
                "not_running",
                &format!(
                    "no verified front door on 127.0.0.1:{port} ({reason}); nothing was signalled"
                ),
                exit_status::REFUSED,
            );
        }
    };
    // SAFETY: SIGTERM to the pid the private state file names, which was
    // just verified as this user's `aethyme mcp front-door serve` process
    // that owns the listener.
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
