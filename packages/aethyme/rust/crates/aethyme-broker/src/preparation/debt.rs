//! Recovering rotation debt.

use super::*;

/// Recover any interrupted rotation for one repository while the caller holds
/// its preparation-cache lease.
///
/// Recovery runs in bounded slices. Each slice re-enters the crash-safe
/// recovery state machine from durable state, exactly as a separate attempt
/// would, so a slice that runs out of time loses nothing: every entry it
/// unlinked stays removed. Between slices the lease is renewed through
/// `progress`, and recovery keeps going for as long as each slice makes
/// progress, up to an overall ceiling. A fixed per-attempt deadline alone
/// cannot drain a retired store larger than one slice's throughput, which is
/// what left `submit prepare` failing on every attempt (#1236).
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn recover_rotation_debt(
    resource_db_path: &Path,
    cache_root: &Path,
    repository: &str,
    expected_root_identity: Option<&[u8]>,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
) -> Result<rotation_debt::RecoveryProgress, PreparationError> {
    recover_rotation_debt_with_limits(
        resource_db_path,
        cache_root,
        repository,
        expected_root_identity,
        root_binding,
        progress,
        SharedCacheRecoveryLimits::default(),
    )
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn recover_rotation_debt_with_limits(
    resource_db_path: &Path,
    cache_root: &Path,
    repository: &str,
    expected_root_identity: Option<&[u8]>,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
    limits: SharedCacheRecoveryLimits,
) -> Result<rotation_debt::RecoveryProgress, PreparationError> {
    ensure_preparation_cache_root_identity(cache_root, expected_root_identity)?;
    ensure_preparation_cache_root_binding(root_binding)?;
    // A diagnostic label only: read without the device comparison, so a
    // renumbered record that recovery will re-prove is still named.
    let generation = rotation_debt::recorded_retired_component(cache_root, repository)
        .ok()
        .flatten();
    let has_debt = generation.is_some();
    let mut recorder = recovery_state::RecoveryRecorder::begin(
        resource_db_path,
        cache_root,
        repository,
        generation,
        now_ms(),
    );
    if has_debt {
        // A retired store is waiting: this is the long part. Say so now, with
        // what an earlier attempt counted as left, instead of scanning again
        // under the lease.
        if let Some((entries, lower_bound)) = recorder.remaining_estimate() {
            cache_activity::set_total(entries, lower_bound);
        }
        cache_activity::announce_now();
    }
    let outcome = run_rotation_recovery_slices(
        |deadline, heartbeat| {
            rotation_debt::recover_with_journal_and_root_guard(
                cache_root,
                resource_db_path,
                repository,
                deadline,
                || {
                    validate_preparation_cache_binding_for_recovery(root_binding)?;
                    heartbeat()
                },
            )
        },
        progress,
        &mut |entries| recorder.slice(entries, now_ms()),
        limits,
    );
    match outcome {
        Ok(recovered) => {
            recorder.complete(0, now_ms());
            Ok(recovered)
        }
        Err(RotationRecoveryStop::Heartbeat(error)) => {
            recorder.incomplete(0, None, error.to_string(), now_ms());
            Err(error)
        }
        Err(RotationRecoveryStop::Incomplete(incomplete)) => {
            let (remaining_text, remaining) = remaining_rotation_debt(cache_root, repository);
            let reason = incomplete.refusal_reason(&remaining_text);
            recorder.incomplete(0, remaining, incomplete.reason.to_string(), now_ms());
            Err(PreparationError::StorageUnavailable {
                path: cache_root.join(repository),
                reason,
            })
        }
    }
}
