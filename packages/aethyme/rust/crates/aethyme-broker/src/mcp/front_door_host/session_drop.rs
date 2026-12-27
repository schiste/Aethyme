use super::*;

impl Drop for SessionProcess {
    fn drop(&mut self) {
        let _span = crate::phase_telemetry::span("mcp_front_door_upstream_stop");
        self.stdin = None;
        let Some(mut child) = self.child.take() else {
            return;
        };
        let Ok(group) = libc::pid_t::try_from(child.id()) else {
            drop(child.kill());
            drop(child.wait());
            return;
        };
        // SAFETY: killpg takes no pointers; the group is our own child's
        // (process_group(0) at spawn) and the child is not yet reaped.
        let _signalled = unsafe { libc::killpg(group, libc::SIGTERM) };
        // Reap it off this thread: a server that ignores SIGTERM is killed
        // after a few seconds without holding the session lock.
        let reaper = std::thread::Builder::new()
            .name("mcp-front-door-reap".into())
            .spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < deadline {
                    if child.try_wait().ok().flatten().is_some() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                // SAFETY: as above; the group is ours and the child unreaped.
                let _killed = unsafe { libc::killpg(group, libc::SIGKILL) };
                drop(child.wait());
            });
        drop(reaper);
    }
}

pub(super) fn open_capped_log(path: &Path) -> io::Result<std::fs::File> {
    use std::os::unix::fs::DirBuilderExt;
    if let Some(directory) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
    }
    if std::fs::metadata(path).is_ok_and(|metadata| metadata.len() > LOG_LIMIT) {
        std::fs::remove_file(path)?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
}
