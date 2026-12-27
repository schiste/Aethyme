//! The background timer lane.

use super::*;

/// The detached worker's timer lane: when a launcher claimed the slot, sweep
/// the broker's own litter, fetch the default branch once (with backoff
/// after failures), then attempt the fast-forward under a nonblocking
/// lifecycle claim that yields to any queued foreground command. Runs on the
/// worker's own thread: Git deadlines are thread-local.
pub(crate) fn run_timer_lane(
    store: &mut crate::BrokerStore,
    main_root: &Path,
    now_ms: i64,
) -> LaneReport {
    let mut report = LaneReport::default();
    if !take_timer_request(store) {
        return report;
    }
    let (config, _) = load_config(main_root);
    if !config.auto_sync {
        return report;
    }
    report.ran = true;
    let litter_started = Instant::now();
    report.litter = {
        let _span = crate::phase_telemetry::span("main_checkout_litter_sweep");
        sweep_broker_litter(main_root, SystemTime::now())
    };
    let litter_ms = litter_started.elapsed().as_millis() as u64;
    let Ok(checkout) = GitRepo::discover(main_root) else {
        return report;
    };
    let mut state = load_state(store).unwrap_or_default();
    let mut fetch_ms = None;
    if let Some(default) = crate::session_push::tracked_default(&checkout)
        && state.next_fetch_at.is_none_or(|next| next <= now_ms)
    {
        report.fetch_attempted = true;
        let started = Instant::now();
        let fetched = {
            let _span = crate::phase_telemetry::span("main_checkout_fetch");
            checkout.fetch_default_branch_for_sync(
                &default.remote,
                &default.branch,
                crate::git::git_timeout().min(FETCH_BUDGET_MAX),
            )
        };
        fetch_ms = Some(started.elapsed().as_millis() as u64);
        match fetched {
            Ok(()) => {
                state.last_fetch_at = Some(now_ms);
                state.fetch_failures = 0;
                state.fetch_error = None;
                state.next_fetch_at = None;
                state.fetch_failing_since = None;
            }
            Err(error) => {
                report.fetch_failed = true;
                state.fetch_failures = state.fetch_failures.saturating_add(1);
                state.fetch_failing_since.get_or_insert(now_ms);
                state.fetch_error = Some(
                    error
                        .to_string()
                        .lines()
                        .next()
                        .unwrap_or("unknown error")
                        .chars()
                        .take(200)
                        .collect(),
                );
                state.next_fetch_at =
                    Some(now_ms.saturating_add(fetch_backoff_ms(&config, state.fetch_failures)));
                crate::phase_telemetry::add("main_checkout_fetch_failed", Duration::ZERO);
            }
        }
    }
    let lock =
        match crate::file_lock::try_acquire_repository_lifecycle_lock(main_root, LIFECYCLE_LANE) {
            Ok(Some(lock)) => lock,
            Ok(None) | Err(_) => {
                // A foreground command waits or holds the lock: skip quietly and
                // keep the request for the next worker run.
                report.yielded_to_foreground = true;
                crate::phase_telemetry::add("main_checkout_sync_yielded", Duration::ZERO);
                crate::warn_unrecorded(
                    "keep the main-checkout sync request",
                    store.meta_set(REQUEST_META_KEY, &now_ms.to_string()),
                );
                save_state(store, &state);
                return report;
            }
        };
    let attempt = attempt(&checkout, main_root, AttemptOptions::worker(&config));
    drop(lock);
    record_attempt_telemetry(
        &attempt,
        "broker.worker",
        serde_json::json!({
            "fetch_ms": fetch_ms,
            "fetch_failed": report.fetch_failed,
            "litter_sweep_ms": litter_ms,
            "litter_swept": report.litter.swept,
            "litter_kept_by_reason": report.litter.kept_by_reason,
        }),
    );
    if let SyncOutcome::Advanced { from, to, .. } = &attempt.outcome {
        note_adopted_sessions(store, &checkout, main_root, from, to);
    }
    let state = apply_attempt(state, &attempt, "broker.worker", now_ms);
    save_state(store, &state);
    report.outcome = Some(attempt.outcome);
    report
}
