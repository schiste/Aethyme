//! Budget checks with background work.

use super::*;

/// Recover any unfinished rotation, then apply the budget: from
/// `background` when that measurement still describes the store (see
/// `cache_measurement::inventory_for_current_store`), otherwise from a
/// bounded foreground inventory.
pub(super) fn shared_cache_budget_with_background(
    request: SharedCacheBudgetRequest<'_>,
    background: Option<&cache_measurement::SharedCacheMeasurement>,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
    scan_limits: SharedCacheScanLimits,
) -> Result<Option<SharedCacheRotation>, PreparationError> {
    let SharedCacheBudgetRequest {
        budget,
        cache_root,
        resource_db_path,
        repository,
        digest,
        expected_root_identity,
        root_binding,
    } = request;
    progress(true)?;
    ensure_preparation_cache_root_binding(root_binding)?;
    ensure_preparation_cache_root_identity(cache_root, expected_root_identity)?;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let _span = crate::phase_telemetry::span("shared_cache_rotation_recovery");
        cache_activity::enter(
            cache_activity::PreparationCacheOperation::RotationRecovery,
            None,
            false,
        );
        recover_rotation_debt(
            resource_db_path,
            cache_root,
            repository,
            expected_root_identity,
            root_binding,
            &mut *progress,
        )?;
    }
    progress(true)?;

    let Some(budget) = budget.filter(|budget| budget.max_bytes > 0) else {
        return Ok(None);
    };
    let store = cache_root.join(repository);
    // Checked here, with the lease held and after recovery, so a store that
    // was rotated or replaced since the background walk is not judged by it.
    let from_background = background.and_then(|measurement| {
        cache_measurement::inventory_for_current_store(measurement, &store, budget.max_bytes)
            .map(|inventory| (measurement, inventory))
    });
    let inventory = if let Some((measurement, inventory)) = from_background {
        // No walk under the lease: the summary carries what the background
        // measurement counted.
        cache_activity::enter(
            cache_activity::PreparationCacheOperation::BudgetInventory,
            None,
            false,
        );
        cache_activity::observe(measurement.entries, Some(measurement.bytes));
        inventory
    } else {
        let _span = crate::phase_telemetry::span("shared_cache_inventory");
        if scan_limits.max_elapsed == SHARED_CACHE_RETRY_ELAPSED {
            crate::phase_telemetry::add("shared_cache_inventory_short_retry", Duration::ZERO);
        }
        cache_activity::enter(
            cache_activity::PreparationCacheOperation::BudgetInventory,
            None,
            true,
        );
        // Stop as soon as the running total passes the budget: the store is
        // over budget whatever the rest of it holds.
        directory_inventory_with_budget(&store, scan_limits, Some(budget.max_bytes), progress)?
    };
    record_shared_cache_inventory(inventory, budget.max_bytes, from_background.is_some());
    progress(true)?;
    // An inventory that stopped at its time or entry limit with the bytes it
    // saw still within budget is inconclusive, and the store is kept: a store
    // is no longer rotated just for being too large to measure in one check.
    // Runaway growth is left to the storage-pressure guard, and repeated
    // inconclusive checks surface in `broker status` advice.
    let (bytes_before, observed_bytes_lower_bound, inventory_complete, rotation_reason) =
        match inventory {
            SharedCacheInventory::Absent => return Ok(None),
            SharedCacheInventory::Complete { bytes } if bytes <= budget.max_bytes => {
                return Ok(None);
            }
            SharedCacheInventory::Complete { bytes } => (
                Some(bytes),
                bytes,
                true,
                SharedCacheRotationReason::BudgetExceeded,
            ),
            SharedCacheInventory::OverBudget {
                observed_bytes_lower_bound,
            } => (
                None,
                observed_bytes_lower_bound,
                false,
                SharedCacheRotationReason::BudgetExceeded,
            ),
            SharedCacheInventory::BoundedIncomplete {
                observed_bytes_lower_bound,
                ..
            } if observed_bytes_lower_bound > budget.max_bytes => (
                None,
                observed_bytes_lower_bound,
                false,
                SharedCacheRotationReason::BudgetExceeded,
            ),
            SharedCacheInventory::BoundedIncomplete { .. } => return Ok(None),
        };
    ensure_preparation_cache_root_identity(cache_root, expected_root_identity)?;
    ensure_preparation_cache_root_binding(root_binding)?;

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    return Err(PreparationError::StorageUnavailable {
        path: store,
        reason: "durable shared-cache rotation recovery is unavailable on this platform".into(),
    });

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let cache_root_identity =
            rotation_debt::DirectoryIdentity::capture(cache_root).map_err(|source| {
                PreparationError::StorageUnavailable {
                    path: cache_root.to_path_buf(),
                    reason: format!("cannot identify the preparation-cache root: {source}"),
                }
            })?;
        let store_identity =
            rotation_debt::DirectoryIdentity::capture(&store).map_err(|source| {
                PreparationError::StorageUnavailable {
                    path: store.clone(),
                    reason: format!("cannot identify the shared preparation cache: {source}"),
                }
            })?;
        let debt = rotation_debt::RotationDebt::new(
            repository,
            &rotation_debt::new_transaction_id(),
            cache_root_identity.clone(),
            store_identity,
        )
        .map_err(|source| PreparationError::StorageUnavailable {
            path: store.clone(),
            reason: format!("cannot record shared-cache rotation intent: {source}"),
        })?;
        let root_identity_bytes = cache_root_identity.encode().map_err(|source| {
            PreparationError::StorageUnavailable {
                path: cache_root.to_path_buf(),
                reason: format!("cannot encode shared-cache root identity: {source}"),
            }
        })?;
        ensure_preparation_cache_root_identity(cache_root, expected_root_identity)?;
        if expected_root_identity.is_some_and(|expected| expected != root_identity_bytes) {
            return Err(PreparationError::StorageUnavailable {
                path: cache_root.to_path_buf(),
                reason: "preparation-cache root differs from the broker's captured identity".into(),
            });
        }
        let payload = rotation_debt::encode(&debt).map_err(|source| {
            PreparationError::StorageUnavailable {
                path: store.clone(),
                reason: format!("cannot encode shared-cache rotation intent: {source}"),
            }
        })?;
        ensure_preparation_cache_root_identity(cache_root, expected_root_identity)?;
        ensure_preparation_cache_root_binding(root_binding)?;
        progress(true)?;
        rotation_journal::publish(
            resource_db_path,
            cache_root,
            &root_identity_bytes,
            repository,
            &payload,
        )
        .map_err(|source| PreparationError::StorageUnavailable {
            path: store.clone(),
            reason: format!("cannot durably journal shared-cache rotation intent: {source}"),
        })?;
        rotation_debt::record_debt_volume(
            resource_db_path,
            cache_root,
            repository,
            &payload,
            &cache_root_identity,
        );
        ensure_preparation_cache_root_identity(cache_root, expected_root_identity)?;
        ensure_preparation_cache_root_binding(root_binding)?;
        progress(true)?;
        rotation_debt::publish_with_root_guard(cache_root, debt, &mut || {
            validate_preparation_cache_binding_for_recovery(root_binding)
        })
        .map_err(|source| PreparationError::StorageUnavailable {
            path: store.clone(),
            reason: format!("cannot publish shared-cache rotation intent: {source}"),
        })?;
        progress(true)?;
        let measured = cache_activity::last_operation(
            cache_activity::PreparationCacheOperation::BudgetInventory,
        );
        let _span = crate::phase_telemetry::span("shared_cache_rotation_drain");
        cache_activity::enter(
            cache_activity::PreparationCacheOperation::RotationDrain,
            None,
            true,
        );
        // The inventory already counted what the drain will unlink, at least
        // up to where it stopped: no second scan under the lease.
        if let Some(measured) = measured {
            cache_activity::set_total(measured.items_done, !inventory_complete);
        }
        let recovery = recover_rotation_debt(
            resource_db_path,
            cache_root,
            repository,
            expected_root_identity,
            root_binding,
            &mut *progress,
        )?;
        progress(true)?;
        if !recovery.found_debt || !recovery.complete {
            return Err(PreparationError::StorageUnavailable {
                path: store.clone(),
                reason: "shared-cache rotation did not complete; retry after recovery".into(),
            });
        }
    }
    Ok(Some(SharedCacheRotation {
        // The key is a digest, never a path: a report must not disclose where
        // the store lives on this machine.
        key: digest[..12.min(digest.len())].to_string(),
        budget_bytes: budget.max_bytes,
        bytes_before,
        observed_bytes_lower_bound,
        bytes_after: 0,
        removed: true,
        inventory_complete,
        rotation_reason,
    }))
}
