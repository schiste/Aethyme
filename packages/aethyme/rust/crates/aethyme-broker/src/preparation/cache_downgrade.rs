//! Downgrading and releasing the cache.

use super::*;

/// Trade a preparation's exclusive hold of a sharing repository's cache for
/// a share, once the work that needed it alone (recovery, the budget check, a
/// rotation) is done and before any step runs.
///
/// Until 2026-11-23 a preparation that took the cache alone for the hourly
/// budget check kept it alone through its own install steps, which are what
/// every sharing preparation runs anyway. On the busiest repository those
/// steps were 85-90% of each exclusive hold (40-270 s), and every preparation
/// that arrived meanwhile waited for them.
///
/// The coordinator has no atomic downgrade, so the exclusive grant is
/// released and a share requested like any sharing preparation's: through
/// the wait queue (reclaiming dead holders as the first acquisition does),
/// then the unfinished-rotation probe under the share. Nothing has linked
/// from or written to the store yet, so the gap between the two grants is
/// harmless. If the probe cannot rule out a rotation another holder left
/// unfinished in that gap, the share is traded back for the cache alone,
/// exactly as a sharing preparation's first acquisition does, and the caller
/// recovers before any step runs.
///
/// Each acquisition here waits at least [`SHARED_CACHE_DOWNGRADE_WAIT_FLOOR`],
/// whatever is left of the caller's `--wait`: the preparation already did
/// the work that needed the cache alone, and failing it because another
/// holder slipped into the gap (with `--wait 0s`, any holder) would waste
/// that work. Whatever grant is held when this returns, success or error,
/// is in `grant`, for the caller to release. Returns the wait spent and the
/// mode held.
pub(super) fn downgrade_preparation_cache(
    coordinator: &mut HostResourceCoordinator,
    grant: &mut Option<crate::HostResourceGrant>,
    request_for: &dyn Fn(SharedCacheMode) -> Result<HostResourceRequest, PreparationError>,
    wait: Duration,
    rotation_unsettled: &mut dyn FnMut() -> bool,
    holder_activity: &dyn Fn() -> Option<String>,
) -> Result<(Duration, SharedCacheMode), PreparationError> {
    let _span = crate::phase_telemetry::span("shared_cache_downgrade");
    let started = Instant::now();
    let wait = wait.max(SHARED_CACHE_DOWNGRADE_WAIT_FLOOR);
    if wait == SHARED_CACHE_DOWNGRADE_WAIT_FLOOR {
        crate::phase_telemetry::add("shared_cache_downgrade_wait_floor", Duration::ZERO);
    }
    let deadline = started + wait;
    release_held_grant(coordinator, grant)?;
    let mut next_notice = Instant::now();
    let mut notice = |message: &str| {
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
    *grant = Some(acquire_reclaiming_dead_holders(
        coordinator,
        &request_for(SharedCacheMode::Shared)?,
        deadline,
        wait,
        &mut notice,
    )?);
    let unsettled = {
        let _span = crate::phase_telemetry::span("shared_cache_rotation_probe");
        rotation_unsettled()
    };
    if !unsettled {
        crate::phase_telemetry::add("shared_cache_downgraded_to_shared", Duration::ZERO);
        return Ok((started.elapsed(), SharedCacheMode::Shared));
    }
    crate::phase_telemetry::add("shared_cache_downgrade_found_rotation", Duration::ZERO);
    release_held_grant(coordinator, grant)?;
    *grant = Some(acquire_reclaiming_dead_holders(
        coordinator,
        &request_for(SharedCacheMode::Exclusive)?,
        deadline,
        wait,
        &mut notice,
    )?);
    Ok((started.elapsed(), SharedCacheMode::Exclusive))
}

/// The least a downgrade's acquisitions wait, not counted against `--wait`.
const SHARED_CACHE_DOWNGRADE_WAIT_FLOOR: Duration = Duration::from_secs(10);

/// Release the grant `grant` holds, if any. On failure the grant stays in
/// `grant`, so the caller's best-effort release still sees it.
fn release_held_grant(
    coordinator: &mut HostResourceCoordinator,
    grant: &mut Option<crate::HostResourceGrant>,
) -> Result<(), PreparationError> {
    if let Some(held) = grant.as_ref() {
        coordinator.release_waiting(held, PREPARATION_RELEASE_WAIT)?;
        grant.take();
    }
    Ok(())
}

/// Acquire `request` by `deadline`, releasing dead holders of this cache
/// on the way, as [`acquire_preparation_cache`] does.
fn acquire_reclaiming_dead_holders(
    coordinator: &mut HostResourceCoordinator,
    request: &HostResourceRequest,
    deadline: Instant,
    announced_wait: Duration,
    notice: &mut dyn FnMut(&str),
) -> Result<crate::HostResourceGrant, PreparationError> {
    let _span = crate::phase_telemetry::span("shared_cache_downgrade_wait");
    let mut reclaims = 0;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match coordinator.acquire_with_wait(request, remaining, &mut *notice) {
            Ok(grant) => return Ok(grant),
            Err(error)
                if reclaims < DEAD_HOLDER_RECLAIMS_PER_PREPARATION
                    && reclaim_dead_cache_holders(coordinator, &error) =>
            {
                reclaims += 1;
            }
            Err(error) => return Err(shared_cache_wait_exhausted(error, announced_wait)),
        }
    }
}

/// The line a waiting prepare repeats: what it waits for and, when the
/// holder reports it, what the holder is doing.
pub(super) fn shared_cache_wait_notice(
    wait: Duration,
    conflict: &str,
    holder: Option<String>,
) -> String {
    let holder = holder.unwrap_or_else(|| {
        "the holder has not reported its current work: it may be an older broker or a \
         cache sweep, or it has been inside one filesystem call for more than 90 s"
            .into()
    });
    format!(
        "waiting up to {}s for the shared preparation cache ({conflict}); {holder}; \
         `--wait 0s` fails fast instead",
        wait.as_secs()
    )
}
