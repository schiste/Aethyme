use super::*;

// --- serve -----------------------------------------------------------------

pub(super) fn spawn_signal_thread(handle: StopHandle) -> io::Result<()> {
    // SAFETY: `sigset_t` is plain data; sigemptyset/sigaddset only write to
    // the set we own, and pthread_sigmask blocks these signals for the
    // calling thread before any other thread exists, so all inherit it.
    let set = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, signal);
        }
        if libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()) != 0 {
            return Err(io::Error::last_os_error());
        }
        set
    };
    std::thread::Builder::new()
        .name("mcp-front-door-signals".into())
        .spawn(move || {
            let mut signal: libc::c_int = 0;
            // SAFETY: waits on the blocked set built above; `signal` is a
            // valid out pointer for the call's duration.
            let waited = unsafe { libc::sigwait(&set, &mut signal) };
            if waited == 0 {
                handle.stop();
            }
        })
        .map(drop)
}

/// Removes the state file when the door exits.
pub(super) struct StateGuard(PathBuf);

impl Drop for StateGuard {
    fn drop(&mut self) {
        crate::warn_unrecorded(
            "remove the front-door state file",
            match std::fs::remove_file(&self.0) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                other => other,
            },
        );
    }
}

pub(super) fn write_state(directory: &Path, port: u16) -> io::Result<StateGuard> {
    let path = directory.join(STATE_FILE);
    let text = json!({"pid": std::process::id(), "port": port, "started_at_ms": super::super::telemetry::now_ms()});
    // A stale file keeps the mode (and owner) it was made with: start over,
    // so the file is always created 0600 by this process.
    match std::fs::remove_file(&path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)?;
    file.write_all(text.to_string().as_bytes())?;
    Ok(StateGuard(path))
}
