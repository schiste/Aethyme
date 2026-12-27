use super::*;

impl Shared {
    pub(super) fn stop_everything(&self) {
        let sessions: Vec<_> = lock(&self.sessions).drain().collect();
        for (_, session) in sessions {
            session.close();
        }
        let _span = crate::phase_telemetry::span("mcp_front_door_upstream_stop");
        for entry in lock(&self.launches).values() {
            if let Ok(Some(ServerLaunch::Http { upstream, .. })) = &entry.launch {
                upstream.stop();
            }
        }
    }

    pub(super) fn request_stop(&self, address: SocketAddr) {
        self.stop.store(true, Ordering::Release);
        if let Some(sender) = lock(&self.stop_signal).as_ref() {
            // The reaper may already be gone.
            if sender.send(()).is_err() {
                return;
            }
        }
        // Wake the accept loop.
        if TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_err() {
            eprintln!("aethyme mcp front-door: could not wake the listener to stop");
        }
    }
}

impl StopHandle {
    pub fn stop(&self) {
        self.shared.request_stop(self.address);
    }
}
