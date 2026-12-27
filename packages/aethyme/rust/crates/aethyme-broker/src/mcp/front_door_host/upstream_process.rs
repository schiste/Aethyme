use super::*;

impl HttpUpstream for ManagedProcess {
    fn ensure_running(&self) -> Result<UpstreamAddr, String> {
        let mut state = lock(&self.state);
        if let Some(running) = state.running.as_mut() {
            if running.child.try_wait().ok().flatten().is_none() {
                return Ok(UpstreamAddr {
                    port: running.port,
                    path: self.path.clone(),
                    bearer: running.token.clone(),
                });
            }
            // It exited: the next request starts a new one.
            state.running = None;
        }
        if let Some((at, reason)) = &state.failed
            && at.elapsed() < FAILURE_BACKOFF
        {
            return Err(reason.clone());
        }
        match self.start() {
            Ok(running) => {
                state.failed = None;
                let address = UpstreamAddr {
                    port: running.port,
                    path: self.path.clone(),
                    bearer: running.token.clone(),
                };
                state.running = Some(running);
                Ok(address)
            }
            Err(reason) => {
                state.failed = Some((Instant::now(), reason.clone()));
                Err(reason)
            }
        }
    }

    fn stop(&self) {
        let running = lock(&self.state).running.take();
        if let Some(mut running) = running {
            super::super::http::stop_child(&mut running.child);
        }
    }

    fn running(&self) -> bool {
        lock(&self.state)
            .running
            .as_mut()
            .is_some_and(|running| running.child.try_wait().ok().flatten().is_none())
    }

    fn authenticated(&self) -> bool {
        !matches!(self.auth, HttpAuth::None)
    }
}
