//! Recording trash rows from a store, without a broker.

use super::*;

/// New work for the paced background pass (see `gc::pass_pacing`).
pub(super) fn record_unattended_work_signal_in(store: &crate::BrokerStore) {
    crate::warn_unrecorded(
        "record the unattended pass work signal",
        store.meta_set(
            crate::gc::pass_pacing::WORK_SIGNAL_KEY,
            &crate::clock::epoch_ms().to_string(),
        ),
    );
}

/// [`Broker::request_checkout_retirement_run`] over a store handle.
pub(super) fn request_checkout_retirement_run_in(store: &crate::BrokerStore) {
    record_unattended_work_signal_in(store);
    crate::gc::due_check::request_due_check(store);
    crate::warn_unrecorded(
        "request a checkout retirement run",
        store.meta_set(
            CHECKOUT_RETIREMENT_DUE_KEY,
            &crate::clock::epoch_ms().to_string(),
        ),
    );
}

/// [`Broker::record_checkout_trash_row`] over a store handle.
pub(super) fn record_checkout_trash_row_in(
    store: &crate::BrokerStore,
    trash_dir: &Path,
    entry: &str,
    row: crate::checkout_trash::TrashRow,
) -> Result<(), String> {
    record_checkout_trash_row_classified_in(store, trash_dir, entry, row)
        .map_err(|error| error.to_string())
}

/// [`record_checkout_trash_row_in`], keeping why it failed.
pub(super) fn record_checkout_trash_row_classified_in(
    store: &crate::BrokerStore,
    trash_dir: &Path,
    entry: &str,
    row: crate::checkout_trash::TrashRow,
) -> Result<(), MetaUpdateFailure> {
    update_store_meta_json_classified(
        store,
        CHECKOUT_RETIREMENT_TRASH_ROWS_KEY,
        |rows: &mut crate::checkout_trash::TrashRows| {
            rows.entry(trash_dir.to_path_buf())
                .or_default()
                .insert(entry.to_string(), row);
        },
    )
}
