//! Whether retirement passes could list processes.

use super::*;

/// Record what a retirement pass learned about the process table: a complete
/// observation, a refusal, or nothing (best effort).
pub(crate) fn record_process_table_observation(
    store: &mut crate::BrokerStore,
    observation: Option<bool>,
    now_ms: i64,
) {
    LAST_PASS_DENIED.with(|denied| denied.set(observation == Some(false)));
    let key = match observation {
        Some(true) => PROCESS_TABLE_OBSERVED_META_KEY,
        Some(false) => PROCESS_TABLE_DENIED_META_KEY,
        None => return,
    };
    update_without_waiting(store, key, |_| Some(now_ms.to_string()));
}

/// Whether the last retirement pass on this thread was refused the process
/// listing; resets. The detached worker stops its retirement lane on it.
pub(crate) fn last_pass_process_table_denied() -> bool {
    LAST_PASS_DENIED.with(std::cell::Cell::take)
}

/// When the process table was last refused with no complete observation
/// since, within [`PROCESS_TABLE_DENIED_ADVICE_MS`]: no retirement pass on
/// this host could judge holders.
pub(crate) fn process_table_denied_since(store: &crate::BrokerStore, now_ms: i64) -> Option<i64> {
    let denied = meta_ms(store, PROCESS_TABLE_DENIED_META_KEY)?;
    let observed = meta_ms(store, PROCESS_TABLE_OBSERVED_META_KEY).unwrap_or(0);
    (denied > observed && now_ms.saturating_sub(denied) <= PROCESS_TABLE_DENIED_ADVICE_MS)
        .then_some(denied)
}
