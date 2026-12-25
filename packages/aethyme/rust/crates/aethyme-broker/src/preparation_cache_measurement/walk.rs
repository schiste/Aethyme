//! Walking the store to measure it.

use super::*;

/// CPU time of the calling thread, so a walk's metric tells waiting (the
/// disk, the scheduler) from work.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn thread_cpu_time() -> Option<Duration> {
    let mut now = std::mem::MaybeUninit::<libc::timespec>::uninit();
    // SAFETY: now is writable storage for a timespec, initialized on success.
    let now = unsafe {
        if libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, now.as_mut_ptr()) != 0 {
            return None;
        }
        now.assume_init()
    };
    Some(Duration::new(
        u64::try_from(now.tv_sec).ok()?,
        u32::try_from(now.tv_nsec).ok()?,
    ))
}

/// Walk one repository's store without a lease. See the module comment for
/// why the result is consistent enough to decide whether a rotation is due.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn measure_store(request: MeasureRequest<'_>) -> Result<Measured, Interrupted> {
    use std::cell::Cell;

    use super::super::{
        SHARED_CACHE_SCAN_MAX_DEPTH, SharedCacheInventoryLimit, SharedCacheScanConcurrency,
        SharedCacheScanLimits, directory_inventory_fd_relative_walk,
    };

    let MeasureRequest {
        cache_root,
        binding_identity,
        expected_root_identity,
        repository,
        budget,
        resource_db_path,
        max_elapsed,
        before_open,
    } = request;
    let Some(root_before) = identity_digest(cache_root) else {
        return Err(Interrupted::new(
            MeasurementInterruptionReason::RootUnavailable,
            Some("the cache root could not be identified".into()),
        ));
    };
    if expected_root_identity.is_some_and(|expected| expected != root_before) {
        return Err(Interrupted::new(
            MeasurementInterruptionReason::RootChanged,
            Some("the cache root's identity changed since the request was queued".into()),
        ));
    }
    if let Some(resource_db_path) = resource_db_path
        && super::super::probe_rotation_recovery(
            cache_root,
            binding_identity,
            resource_db_path,
            ROTATION_PROBE_MAX_ENTRIES,
            Instant::now() + ROTATION_PROBE_BUDGET,
        ) != rotation_debt::DebtProbe::NoDebt
    {
        return Err(Interrupted::new(
            MeasurementInterruptionReason::RotationPending,
            None,
        ));
    }
    let store = cache_root.join(repository);
    let store_before = identity_digest(&store);
    let held_at_start = prepare_holds_cache(resource_db_path, repository);
    let threshold = over_budget_threshold(budget);
    let deadline = Instant::now() + max_elapsed;
    let seen = Cell::new((0_u64, 0_u64));
    let memory_stop = Cell::new(false);
    let mut on_entry = |entries: u64, bytes: u64| -> Result<(), PreparationError> {
        seen.set((entries, bytes));
        // At the first entry and then once per batch.
        if (entries.saturating_sub(1)).is_multiple_of(PACING_BATCH_ENTRIES)
            && unattended_pacing::before_unattended_scan_batch(
                Some(deadline),
                if entries <= 1 {
                    0
                } else {
                    PACING_BATCH_ENTRIES
                },
                SCAN_ENTRIES_PER_SECOND,
            ) == unattended_pacing::PressureVerdict::MemoryBackoff
        {
            memory_stop.set(true);
            return Err(PreparationError::LivenessIncomplete {
                reason: "memory pressure".into(),
            });
        }
        Ok(())
    };
    let walked = directory_inventory_fd_relative_walk(
        &store,
        SharedCacheScanLimits {
            max_entries: usize::MAX,
            max_depth: SHARED_CACHE_SCAN_MAX_DEPTH,
            max_elapsed,
        },
        Some(threshold),
        SharedCacheScanConcurrency::Concurrent,
        before_open,
        &mut |_| Ok(()),
        &mut on_entry,
    );
    let (entries_seen, bytes_seen) = seen.get();
    let interrupted = |reason, detail| Interrupted {
        reason,
        detail,
        entries: entries_seen,
        bytes: bytes_seen,
        store_identity: store_before.clone(),
    };
    let (inventory, counts) = match walked {
        Ok(walked) => walked,
        Err(_) if memory_stop.get() => {
            return Err(interrupted(
                MeasurementInterruptionReason::MemoryPressure,
                None,
            ));
        }
        Err(error) => {
            let detail = match error {
                PreparationError::StorageUnavailable { reason, .. } => reason,
                _ => "the walk could not read the store".into(),
            };
            return Err(interrupted(
                MeasurementInterruptionReason::ScanRefused,
                Some(detail),
            ));
        }
    };
    // A rotation, remount or replacement while the walk ran means it may
    // have counted a tree that is no longer the store: discard it.
    if identity_digest(cache_root).as_deref() != Some(root_before.as_str())
        || identity_digest(&store) != store_before
    {
        return Err(interrupted(
            MeasurementInterruptionReason::RootChanged,
            Some("the cache root or the store changed while it was measured".into()),
        ));
    }
    let concurrent_activity =
        counts.skipped > 0 || held_at_start || prepare_holds_cache(resource_db_path, repository);
    let measured = |outcome, complete, bytes| Measured {
        root_identity: Some(root_before.clone()),
        store_identity: store_before.clone(),
        outcome,
        complete,
        bytes,
        entries: counts.entries,
        skipped: counts.skipped,
        concurrent_activity,
    };
    match inventory {
        SharedCacheInventory::Absent => Ok(measured(MeasurementOutcome::WithinBudget, true, 0)),
        SharedCacheInventory::Complete { bytes } if bytes <= budget => {
            Ok(measured(MeasurementOutcome::WithinBudget, true, bytes))
        }
        SharedCacheInventory::Complete { bytes } if bytes <= threshold => {
            Ok(measured(MeasurementOutcome::WithinMargin, true, bytes))
        }
        SharedCacheInventory::Complete { bytes } => {
            Ok(measured(MeasurementOutcome::OverBudget, true, bytes))
        }
        SharedCacheInventory::OverBudget {
            observed_bytes_lower_bound,
        } => Ok(measured(
            MeasurementOutcome::OverBudget,
            false,
            observed_bytes_lower_bound,
        )),
        SharedCacheInventory::BoundedIncomplete {
            limit: SharedCacheInventoryLimit::Time,
            ..
        } => Err(interrupted(MeasurementInterruptionReason::Deadline, None)),
        SharedCacheInventory::BoundedIncomplete { .. } => Err(interrupted(
            MeasurementInterruptionReason::ScanRefused,
            Some("the walk stopped at an entry limit".into()),
        )),
    }
}
