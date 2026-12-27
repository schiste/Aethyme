//! Compare-and-set updates that never wait.

use super::*;

/// Compare-and-set attempts for stale-session bookkeeping: a few, a short
/// pause apart, in the detached worker (nobody waits on it); one anywhere
/// else, so a foreground command never waits on another writer.
fn bookkeeping_attempts() -> usize {
    if crate::file_lock::in_detached_background_worker() {
        5
    } else {
        1
    }
}

/// Rewrite `key` with `update(current)` by compare-and-set, never waiting on
/// another database writer and retrying only per [`bookkeeping_attempts`].
/// `update` returns `None` when nothing needs writing. A write lost to a busy
/// database only makes the status report one pass stale.
pub(super) fn update_without_waiting(
    store: &mut crate::BrokerStore,
    key: &str,
    update: impl Fn(Option<&str>) -> Option<String>,
) {
    let attempts = bookkeeping_attempts();
    for attempt in 0..attempts {
        if attempt > 0 {
            std::thread::sleep(BOOKKEEPING_RETRY_PAUSE);
        }
        let current = match store.meta_get_for_session_retirement(key) {
            Ok(current) => current,
            Err(crate::BrokerError::SessionRetirementDatabaseBusy) => continue,
            Err(error) => {
                crate::warn_unrecorded("read stale-session bookkeeping", Err::<(), _>(error));
                return;
            }
        };
        let Some(value) = update(current.as_deref()) else {
            return;
        };
        match store.meta_compare_and_set_for_session_retirement(key, current.as_deref(), &value) {
            Ok(true) => return,
            Ok(false) | Err(crate::BrokerError::SessionRetirementDatabaseBusy) => {}
            Err(error) => {
                crate::warn_unrecorded("record stale-session bookkeeping", Err::<(), _>(error));
                return;
            }
        }
    }
    crate::phase_telemetry::add("stale_bookkeeping_write_lost", Duration::ZERO);
}
