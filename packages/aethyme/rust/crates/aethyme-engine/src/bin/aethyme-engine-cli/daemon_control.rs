//! Writing a map into the graph store.

use super::*;

#[cfg(unix)]
pub(super) fn daemon_stop_action(repo: &Path) -> Result<(), String> {
    let pidfile = aethyme_engine::daemon::pidfile_path_for(repo);
    let Ok(pid_str) = std::fs::read_to_string(&pidfile) else {
        eprintln!("engine daemon: not running");
        return Ok(());
    };
    let Ok(pid) = pid_str.trim().parse::<i32>() else {
        let _ = std::fs::remove_file(&pidfile);
        eprintln!("engine daemon: stale pidfile cleaned");
        return Ok(());
    };
    // SAFETY: `kill` takes the pid and signal by value and dereferences no
    // pointer this crate owns, so `pid` only has to be a valid i32 — which
    // `parse` produced above. The target is this tool's own daemon, read from
    // its pidfile, and the ESRCH case below handles an already-exited process.
    let result = unsafe { libc::kill(pid, libc::SIGTERM) };
    if result == 0 {
        let _ = std::fs::remove_file(&pidfile);
        eprintln!("engine daemon: SIGTERM sent to pid {pid}");
    } else {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ESRCH) {
            let _ = std::fs::remove_file(&pidfile);
            eprintln!("engine daemon: pid {pid} already gone, pidfile cleaned");
        } else {
            return Err(format!("kill pid {pid}: {err}"));
        }
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn daemon_status_action(repo: &Path) -> Result<(), String> {
    let socket = aethyme_engine::daemon::socket_path_for(repo);
    if !socket.exists() {
        eprintln!(
            "engine daemon: not running ({} does not exist)",
            socket.display()
        );
        std::process::exit(1);
    }
    match aethyme_engine::daemon::send_request(&socket, &serde_json::json!({"command":"ping"})) {
        Ok(response) => {
            let trimmed = response.trim();
            println!("engine daemon: {trimmed}");
            Ok(())
        }
        Err(e) => {
            eprintln!("engine daemon: socket exists but ping failed: {e}");
            std::process::exit(1);
        }
    }
}
