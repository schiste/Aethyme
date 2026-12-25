//! Whether the installed runtime matches, and whether a retry is pending.

use super::*;

pub(crate) fn artifact_worker_runtime_is_aligned() -> bool {
    let Some((router, engine)) = artifact_worker_binaries() else {
        return false;
    };
    let router_version = worker_binary_version(&router);
    let engine_version = worker_binary_version(&engine);
    let router_identity = router_version
        .as_deref()
        .and_then(crate::install_health::build_identity);
    let engine_identity = engine_version
        .as_deref()
        .and_then(crate::install_health::build_identity);
    matches!(
        crate::install_health::pair_state(router_identity, engine_identity),
        crate::install_health::PairState::Aligned(_)
    )
}

pub(in super::super) fn worker_retry_pending(
    store: &crate::BrokerStore,
    namespace: &str,
    now: i64,
) -> Result<bool, BrokerOpError> {
    Ok(store
        .meta_get(&scoped_artifact_sweep_key(
            namespace,
            ARTIFACT_SWEEP_RETRY_AFTER_KEY,
        ))?
        .and_then(|value| value.parse::<i64>().ok())
        .is_some_and(|retry_after| retry_after > now))
}
