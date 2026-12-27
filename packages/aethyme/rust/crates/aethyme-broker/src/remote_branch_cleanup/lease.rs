//! The lease and backoff of a pass.

use super::*;

impl Broker {
    /// Take the single-pass lease, or `None` while another pass holds an
    /// unexpired one. Returns the value written, which releasing compares.
    pub(super) fn take_cleanup_lease(&mut self) -> Option<String> {
        let now = crate::clock::epoch_ms();
        let store = self.store_ref();
        let current = store.meta_get(META_RUNNING_UNTIL).ok()?;
        if current
            .as_deref()
            .and_then(|value| value.parse::<i64>().ok())
            .is_some_and(|until| until > now)
        {
            return None;
        }
        let mine = now.saturating_add(RUNNING_LEASE_MS).to_string();
        store
            .meta_compare_and_set(META_RUNNING_UNTIL, current.as_deref(), &mine)
            .ok()?
            .then_some(mine)
    }

    pub(super) fn release_cleanup_lease(&mut self, lease: Option<&str>) {
        if let Some(lease) = lease {
            crate::warn_unrecorded(
                "release the remote branch cleanup lease",
                self.store_ref()
                    .meta_compare_and_set(META_RUNNING_UNTIL, Some(lease), "0"),
            );
        }
    }

    pub(super) fn record_cleanup_failure(&mut self, error: &str) {
        self.add_to_counter(META_FAILURES, 1);
        let consecutive = self
            .store_ref()
            .meta_get(META_CONSECUTIVE_FAILURES)
            .ok()
            .flatten()
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(0)
            .saturating_add(1);
        let until = crate::clock::epoch_ms().saturating_add(backoff_ms(consecutive));
        crate::warn_unrecorded(
            "record the remote branch cleanup backoff",
            self.store()
                .meta_set(META_CONSECUTIVE_FAILURES, &consecutive.to_string()),
        );
        crate::warn_unrecorded(
            "record the remote branch cleanup backoff",
            self.store()
                .meta_set(META_BACKOFF_UNTIL, &until.to_string()),
        );
        eprintln!("warning: remote branch cleanup stopped and backs off: {error}");
    }
}
