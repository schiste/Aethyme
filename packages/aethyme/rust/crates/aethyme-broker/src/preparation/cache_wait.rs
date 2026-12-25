//! Waiting for the preparation cache.

use super::*;

pub(super) fn is_resource_contention(error: &crate::HostResourceError) -> bool {
    matches!(
        error,
        crate::HostResourceError::Conflict { code, .. } if code == "resource_contention"
    )
}

/// Name the remedy when ordinary contention outlasted the `--wait` budget.
///
/// The bare conflict ("exclusive key is held by lease ...") reads like a fault
/// and left callers guessing whether to retry. The code and conflicts are kept
/// so the exit class stays "resource contention"; a dead holder or a policy
/// mismatch already carries its own remedy and passes through unchanged.
pub(super) fn shared_cache_wait_exhausted(
    error: crate::HostResourceError,
    wait: Duration,
) -> PreparationError {
    match error {
        crate::HostResourceError::Conflict {
            code,
            message,
            conflicts,
        } if code == "resource_contention" => {
            crate::phase_telemetry::add("shared_cache_wait_exhausted", wait);
            crate::HostResourceError::Conflict {
                code,
                message: format!(
                    "{message}; the shared preparation cache stayed busy for the whole {}s \
                     --wait budget and nothing was prepared: rerun the same prepare command \
                     to keep waiting, or pass a longer --wait",
                    wait.as_secs()
                ),
                conflicts,
            }
            .into()
        }
        error => error.into(),
    }
}

/// Take the repository's shared cache for one preparation.
///
/// `sharing` is the repository's opt-in. Without it, and whenever the cache
/// has work that must not overlap a running step, the preparation holds the
/// cache alone. `rotation_unsettled` runs only while a share is held: nothing
/// can publish a rotation meanwhile, so "no debt" stays true until release.
/// `holder_activity` says what the current holder reports doing, for the
/// waiting notice.
pub(super) fn acquire_preparation_cache(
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
    let deadline = Instant::now() + wait;
    let mut reclaims = 0;
    loop {
        // The first attempt gets the caller's budget unchanged, so the wait
        // it announces is the one that was asked for; a retry after a reclaim
        // gets what is left of it.
        let remaining = if reclaims == 0 {
            wait
        } else {
            deadline.saturating_duration_since(Instant::now())
        };
        let attempt = acquire_preparation_cache_once(
            coordinator,
            request_for,
            sharing,
            budget_check,
            remaining,
            &mut *rotation_unsettled,
            holder_activity,
        );
        match attempt {
            Err(PreparationError::HostResource(error))
                if reclaims < DEAD_HOLDER_RECLAIMS_PER_PREPARATION
                    && reclaim_dead_cache_holders(coordinator, &error) =>
            {
                reclaims += 1;
            }
            attempt => return attempt,
        }
    }
}
