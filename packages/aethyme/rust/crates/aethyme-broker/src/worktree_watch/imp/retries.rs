//! Backing off after a failed watch.

use super::*;

/// When an unwatchable worktree may be tried again: one second after the
/// first failure, doubling up to [`RETRY_MAX`], forgotten on success.
/// Without it a worktree whose watch never starts built and dropped a
/// watcher every second.
#[derive(Default)]
pub(crate) struct Retries {
    pub(super) next: HashMap<String, (Instant, Duration)>,
}

impl Retries {
    pub(crate) fn due(&self, key: &str, now: Instant) -> bool {
        self.next.get(key).is_none_or(|(at, _)| now >= *at)
    }

    pub(crate) fn failed(&mut self, key: &str, now: Instant) {
        let delay = self
            .next
            .get(key)
            .map_or(RETRY_FIRST, |(_, delay)| (*delay * 2).min(RETRY_MAX));
        self.next.insert(key.to_string(), (now + delay, delay));
    }

    pub(crate) fn forget(&mut self, key: &str) {
        self.next.remove(key);
    }

    #[cfg(test)]
    pub(crate) fn delay(&self, key: &str) -> Option<Duration> {
        self.next.get(key).map(|(_, delay)| *delay)
    }
}
