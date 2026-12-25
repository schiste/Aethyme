//! Reading and writing pass state.

use super::*;

pub(in super::super) fn read_last_pass(store: &BrokerStore) -> Option<LastPass> {
    store
        .meta_get(LAST_PASS_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
}

pub(in super::super) fn write_last_pass(store: &BrokerStore, last: &LastPass) {
    crate::warn_unrecorded(
        "record the unattended pass summary",
        store.meta_set(
            LAST_PASS_KEY,
            &serde_json::to_string(last).unwrap_or_default(),
        ),
    );
}

/// Read the fingerprint; `None` when the store cannot answer (the caller
/// then runs: pacing never holds work back on a guess).
pub(in super::super) fn read_fingerprint(
    store: &BrokerStore,
    default_tip: Option<String>,
) -> Option<Fingerprint> {
    let (revision, witness_revision) = store.cleanup_authority_revisions().ok()?;
    let work_signal_ms = store
        .meta_get(WORK_SIGNAL_KEY)
        .ok()?
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(0);
    Some(Fingerprint {
        revision,
        witness_revision,
        work_signal_ms,
        default_tip,
    })
}
