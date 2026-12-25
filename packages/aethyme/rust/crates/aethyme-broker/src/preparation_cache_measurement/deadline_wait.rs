//! Waiting after a walk ran past its deadline.

use super::*;

impl DeadlineWait {
    pub(super) fn is_for(
        &self,
        repository: &str,
        cache_root_key: &str,
        store_identity: &str,
    ) -> bool {
        self.repository == repository
            && self.cache_root_key == cache_root_key
            && self.store_identity == store_identity
    }

    /// Until when the store waits, if it still does.
    pub(super) fn until(&self, now: i64) -> Option<i64> {
        still_waiting(self.until_ms, now).then_some(self.until_ms)
    }
}

pub(super) fn deadline_wait_key(cache_root_key: &str) -> String {
    format!("{DEADLINE_WAIT_KEY_PREFIX}{cache_root_key}")
}

/// The wait after the `consecutive`-th deadline of one store.
pub(super) fn deadline_wait_ms(consecutive: u32) -> i64 {
    if consecutive <= 1 {
        RETRY_AFTER_DEADLINE_MS
    } else {
        MAX_RETRY_AFTER_MS
    }
}
