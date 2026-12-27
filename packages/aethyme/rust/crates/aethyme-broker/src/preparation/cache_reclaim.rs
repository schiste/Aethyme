//! Reclaiming dead holders.

use super::*;

/// A preparation reclaims at most this many dead holders before it reports
/// the conflict. One is the expected case; the bound only stops a loop.
pub(super) const DEAD_HOLDER_RECLAIMS_PER_PREPARATION: u32 = 3;

/// Release the preparation-cache leases this conflict names whose holder
/// process is gone, and say whether any was released.
///
/// A preparation that was killed (a closed agent tab, a timeout, a crash)
/// never releases its lease, and waiting cannot. Until 2026-11-12 every later
/// preparation in the repository then refused and asked for `resources
/// reconcile`, which adds no information: the broker had already proven the
/// holder gone. Only a lease that holds nothing but this cache is released
/// here; gate build caches and every other resource keep the reviewed path.
pub(super) fn reclaim_dead_cache_holders(
    coordinator: &mut HostResourceCoordinator,
    error: &crate::HostResourceError,
) -> bool {
    let crate::HostResourceError::Conflict { conflicts, .. } = error else {
        return false;
    };
    let named = conflicts
        .iter()
        .filter(|conflict| conflict.code == "orphaned_holder" && conflict.kind == "exclusive_key")
        .filter_map(|conflict| conflict.owning_lease.as_deref());
    let Ok(leases) = coordinator.list(false) else {
        return false;
    };
    let mut reclaimed = false;
    for lease_id in named {
        let Some(lease) = leases.iter().find(|lease| lease.lease_id == lease_id) else {
            continue;
        };
        let only_this_cache = !lease.allocations.is_empty()
            && lease.allocations.iter().all(|allocation| {
                matches!(
                    allocation.key.as_str(),
                    "preparation_cache" | "preparation_cache_users"
                )
            });
        if !only_this_cache {
            continue;
        }
        if let Ok(Some(released)) = coordinator.reconcile_dead_holder(lease_id, lease.generation) {
            crate::phase_telemetry::add("shared_cache_dead_holder_reclaimed", Duration::ZERO);
            eprintln!(
                "reclaimed the shared preparation cache from lease {} (generation {}): its \
                 holder process {} is gone",
                released.lease_id,
                released.generation,
                released
                    .holder_pid
                    .map_or_else(|| "unknown".to_string(), |pid| pid.to_string()),
            );
            reclaimed = true;
        }
    }
    reclaimed
}

/// One attempt of [`acquire_preparation_cache`].
pub(super) fn acquire_preparation_cache_once(
    coordinator: &mut HostResourceCoordinator,
    request_for: &dyn Fn(SharedCacheMode) -> Result<HostResourceRequest, PreparationError>,
    sharing: bool,
    budget_check: Option<ExclusiveNeed>,
    wait: Duration,
    rotation_unsettled: &mut dyn FnMut() -> bool,
    holder_activity: &dyn Fn() -> Option<String>,
) -> Result<
    (
        crate::HostResourceGrant,
        SharedCacheMode,
        Option<ExclusiveNeed>,
    ),
    PreparationError,
> {
    let _span = crate::phase_telemetry::span("shared_cache_acquire");
    let deadline = Instant::now() + wait;
    let mut next_notice = Instant::now();
    let mut notice = |message: &str| {
        // Keeps this waiter's own record fresh for `prepare status`.
        cache_activity::tick();
        let now = Instant::now();
        if now >= next_notice {
            eprintln!(
                "{}",
                shared_cache_wait_notice(wait, message, holder_activity())
            );
            next_notice = now + SHARED_CACHE_WAIT_NOTICE_INTERVAL;
        }
    };
    let alone = |coordinator: &mut HostResourceCoordinator,
                 notice: &mut dyn FnMut(&str)|
     -> Result<crate::HostResourceGrant, PreparationError> {
        let request = request_for(SharedCacheMode::Exclusive)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        coordinator
            .acquire_with_wait(&request, remaining, notice)
            .map_err(|error| shared_cache_wait_exhausted(error, wait))
    };
    if !sharing {
        return Ok((
            alone(coordinator, &mut notice)?,
            SharedCacheMode::Exclusive,
            None,
        ));
    }
    match budget_check {
        Some(need @ ExclusiveNeed::BudgetCheckOverdue) => {
            return Ok((
                alone(coordinator, &mut notice)?,
                SharedCacheMode::Exclusive,
                Some(need),
            ));
        }
        Some(need) => {
            // Only if nothing else is using the cache right now: the check
            // can wait for a quieter moment, this preparation should not.
            match coordinator.acquire(&request_for(SharedCacheMode::Exclusive)?) {
                Ok(grant) => return Ok((grant, SharedCacheMode::Exclusive, Some(need))),
                Err(error) if is_resource_contention(&error) => {}
                Err(error) => return Err(error.into()),
            }
        }
        None => {}
    }
    let request = request_for(SharedCacheMode::Shared)?;
    let grant = coordinator
        .acquire_with_wait(&request, wait, &mut notice)
        .map_err(|error| shared_cache_wait_exhausted(error, wait))?;
    let unsettled = {
        let _span = crate::phase_telemetry::span("shared_cache_rotation_probe");
        rotation_unsettled()
    };
    if !unsettled {
        return Ok((grant, SharedCacheMode::Shared, None));
    }
    coordinator.release_waiting(&grant, PREPARATION_RELEASE_WAIT)?;
    Ok((
        alone(coordinator, &mut notice)?,
        SharedCacheMode::Exclusive,
        Some(ExclusiveNeed::Recovery),
    ))
}
