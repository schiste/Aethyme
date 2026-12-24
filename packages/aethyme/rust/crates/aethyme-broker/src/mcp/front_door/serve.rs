use super::*;

impl FrontDoor {
    /// Accept connections until stopped, then close every session and stop
    /// every upstream the door started.
    pub fn serve(self) -> io::Result<()> {
        let address = self.listener.local_addr()?;
        let (stop_sender, stop_receiver) = channel::<()>();
        *lock(&self.shared.stop_signal) = Some(stop_sender);
        let reaper_shared = Arc::clone(&self.shared);
        let reaper = thread::Builder::new()
            .name("mcp-front-door-reaper".into())
            .spawn(move || reap_loop(&reaper_shared, &stop_receiver, address))?;
        for stream in self.listener.incoming() {
            if self.shared.stop.load(Ordering::Acquire) {
                break;
            }
            let Ok(stream) = stream else {
                self.shared
                    .event("-", "accept_failed", None, BTreeMap::new(), true);
                thread::sleep(open_files::ACCEPT_RETRY);
                continue;
            };
            if self.shared.connections.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
                self.shared.connections.fetch_sub(1, Ordering::AcqRel);
                self.shared.counters.refused.fetch_add(1, Ordering::Relaxed);
                refuse_busy(stream);
                continue;
            }
            let shared = Arc::clone(&self.shared);
            let spawned = thread::Builder::new()
                .name("mcp-front-door-conn".into())
                .spawn(move || {
                    handle_connection(&shared, stream);
                    shared.connections.fetch_sub(1, Ordering::AcqRel);
                });
            if let Err(error) = spawned {
                self.shared.connections.fetch_sub(1, Ordering::AcqRel);
                eprintln!("aethyme mcp front-door: could not start a connection thread: {error}");
            }
        }
        self.shared.request_stop(address);
        if reaper.join().is_err() {
            eprintln!("aethyme mcp front-door: the reaper thread panicked");
        }
        self.shared.stop_everything();
        Ok(())
    }
}

pub(super) fn refuse_busy(mut stream: TcpStream) {
    // The connection is dropped right after; a failed write changes nothing.
    if stream
        .set_write_timeout(Some(Duration::from_secs(1)))
        .is_ok()
    {
        answered(stream.write_all(
            b"HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        ));
    }
}
