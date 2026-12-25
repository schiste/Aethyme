//! Following the holder of the cache.

use super::*;

/// [`acquire_preparation_cache`], waiting past `--wait` for as long as the
/// holder is another session making progress (its live activity record,
/// `holder`), bounded by [`outcome_recovery::SHARED_CACHE_FOLLOW_MAX`].
///
/// One session's 30-minute install used to fail every other session's
/// prepare after 60 s, and their agents retried in a loop (one polled
/// `prepare status` 31 times). Waiting for the fill and then taking the
/// cache reuses what the holder just stored. When it does give up, the
/// refusal carries a structured `retry_prepare` action with
/// `retry_after_seconds`.
#[allow(clippy::too_many_arguments)]
pub(super) fn acquire_preparation_cache_following_holder(
    coordinator: &mut HostResourceCoordinator,
    request_for: &dyn Fn(SharedCacheMode) -> Result<HostResourceRequest, PreparationError>,
    sharing: bool,
    budget_check: Option<ExclusiveNeed>,
    wait: Duration,
    rotation_unsettled: &mut dyn FnMut() -> bool,
    holder_activity: &dyn Fn() -> Option<String>,
    holder: &dyn Fn() -> Option<cache_activity::PreparationCacheActivity>,
    session_id: i64,
) -> Result<
    (
        crate::HostResourceGrant,
        SharedCacheMode,
        Option<ExclusiveNeed>,
    ),
    PreparationError,
> {
    let started = Instant::now();
    let mut followed = false;
    loop {
        let attempt = acquire_preparation_cache(
            coordinator,
            request_for,
            sharing,
            budget_check,
            wait,
            &mut *rotation_unsettled,
            holder_activity,
        );
        let contended = matches!(
            &attempt,
            Err(PreparationError::HostResource(error)) if is_resource_contention(error)
        );
        if !contended {
            if followed {
                crate::phase_telemetry::add("shared_cache_waited_for_fill", started.elapsed());
            }
            return attempt;
        }
        let current = holder();
        match outcome_recovery::follow_holder_decision(
            wait,
            started.elapsed(),
            current.as_ref(),
            now_ms(),
        ) {
            outcome_recovery::FollowDecision::Follow { line } => {
                followed = true;
                crate::phase_telemetry::add("shared_cache_followed_holder", Duration::ZERO);
                eprintln!("{line}");
            }
            outcome_recovery::FollowDecision::GiveUp => {
                if followed {
                    crate::phase_telemetry::add(
                        "shared_cache_waited_for_fill_gave_up",
                        started.elapsed(),
                    );
                }
                crate::session_auto_close::set_refusal_action(
                    outcome_recovery::busy_cache_retry_action(session_id, current.as_ref()),
                );
                return attempt;
            }
        }
    }
}
