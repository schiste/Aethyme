use super::*;

// A failed thread spawn drops its closure without running it. Until the
// waiter actually starts, retain responsibility for the published child.
pub(super) struct PendingWaiter {
    pub(super) child: Option<Child>,
    pub(super) upstream: Arc<Upstream>,
    pub(super) generation: u64,
}

impl PendingWaiter {
    pub(super) fn new(child: Child, upstream: &Arc<Upstream>, generation: u64) -> Self {
        Self {
            child: Some(child),
            upstream: Arc::clone(upstream),
            generation,
        }
    }

    pub(super) fn take(mut self) -> Child {
        self.child
            .take()
            .expect("waiter can take ownership only once")
    }
}

impl Drop for PendingWaiter {
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        send_signal(child.id(), libc::SIGKILL);
        let _reaped = child.wait();
        let (lease, record) = {
            let mut state = lock(&self.upstream.state);
            state.reaped = state.reaped.max(self.generation);
            if state.generation != self.generation {
                return;
            }
            state.phase.stop();
            state.pid = None;
            state.writer = None;
            (state.lease.take(), state.record.take())
        };
        release_lease(lease);
        if let Some(record) = record {
            let _removed = fs::remove_file(record);
        }
        self.upstream.ready.notify_all();
    }
}
