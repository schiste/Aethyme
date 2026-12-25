//! Stopping the service and running it under the supervisor.

use super::*;

impl Drop for WorktreeWatchService {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            hint(thread.join());
        }
    }
}

impl SupervisorWork for WorktreeWatchService {
    fn tick(&mut self) -> TickOutcome {
        let needed = wanted(&self.directory)
            .into_iter()
            .any(|(_, _, age)| age < WANTED_ACTIVE);
        if needed {
            self.ensure_thread();
        }
        TickOutcome {
            needs_supervisor: needed,
        }
    }
}
