//! Views acknowledged only once their envelope reached stdout.

use super::*;

thread_local! {
    // A changed view is acknowledged only after its envelope reaches stdout.
    pub(super) static PENDING_PEER_VIEWS: std::cell::RefCell<Vec<(std::path::PathBuf, serde_json::Value, Option<crate::file_lock::ExclusiveFileLock>)>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub(super) fn acknowledge_peer_views() {
    PENDING_PEER_VIEWS.with(|pending| {
        for (path, value, _lock) in pending.borrow_mut().drain(..) {
            save_hook_state(Some(&path), &value);
        }
    });
}

/// Record `value` at `path` once this hook's envelope has reached stdout.
pub(crate) fn save_after_delivery(path: std::path::PathBuf, value: serde_json::Value) {
    PENDING_PEER_VIEWS.with(|pending| pending.borrow_mut().push((path, value, None)));
}
