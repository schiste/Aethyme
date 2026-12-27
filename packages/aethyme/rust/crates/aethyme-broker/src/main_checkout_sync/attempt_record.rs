//! Recording the result of an attempt.

use super::*;

/// Fold one attempt into the recorded state.
pub(crate) fn apply_attempt(
    mut state: MainCheckoutStatus,
    attempt: &Attempt,
    trigger: &str,
    now_ms: i64,
) -> MainCheckoutStatus {
    let observed = &attempt.observed;
    state.branch = observed.branch.clone();
    state.upstream_ref = observed.upstream_ref.clone();
    state.head = observed.head.clone();
    state.upstream_head = observed.upstream_head.clone();
    state.behind = observed.behind;
    state.ahead = observed.ahead;
    state.last_attempt_at = Some(now_ms);
    state.trigger = Some(trigger.to_string());
    state.blocking_paths.clear();
    state.blocking_paths_omitted = 0;
    state.blocking_session_id = observed.blocking_session_id;
    let hold = match &attempt.outcome {
        SyncOutcome::Held(hold) => {
            state.last_result = Some("held".into());
            Some(hold)
        }
        SyncOutcome::Advanced { remaining, .. } => {
            state.last_result = Some("advanced".into());
            remaining.as_ref()
        }
        SyncOutcome::Current => {
            state.last_result = Some("current".into());
            None
        }
        SyncOutcome::NoUpstream => {
            state.last_result = Some("no_upstream".into());
            None
        }
    };
    if state.behind == Some(0) {
        state.last_sync_at = Some(now_ms);
    }
    // `behind_since` marks when the checkout first fell behind: it survives a
    // change of hold reason and an attempt that could not observe the count
    // (an early hold such as a live session), and is cleared only by a
    // measurement that finds the checkout current.
    if state.behind.unwrap_or(0) > 0 {
        state.behind_since.get_or_insert(now_ms);
    } else if state.behind == Some(0) || attempt.outcome == SyncOutcome::NoUpstream {
        state.behind_since = None;
    }
    match hold {
        None => {
            state.reason = None;
            state.detail = None;
            state.next_command = None;
        }
        Some(hold) => {
            state.reason = Some(hold.reason);
            state.detail = Some(hold.message.clone());
            state.next_command = Some(hold.command.clone());
            state.blocking_paths = hold
                .paths
                .iter()
                .take(BLOCKING_PATH_LIMIT)
                .cloned()
                .collect();
            state.blocking_paths_omitted =
                hold.paths.len().saturating_sub(BLOCKING_PATH_LIMIT) as u64;
        }
    }
    state
}

/// Record phase metrics for one attempt.
pub(super) fn record_attempt_telemetry(attempt: &Attempt, trigger: &str, extra: serde_json::Value) {
    crate::phase_telemetry::add("main_checkout_sync_attempt", Duration::ZERO);
    let (result, reason, commits) = match &attempt.outcome {
        SyncOutcome::Current => ("current", None, 0),
        SyncOutcome::Advanced {
            commits, remaining, ..
        } => (
            "advanced",
            remaining.as_ref().map(|hold| hold.reason),
            *commits,
        ),
        SyncOutcome::Held(hold) => ("held", Some(hold.reason), 0),
        SyncOutcome::NoUpstream => ("no_upstream", None, 0),
    };
    crate::phase_telemetry::add(
        match result {
            "current" => "main_checkout_sync_current",
            "advanced" => "main_checkout_sync_advanced",
            "no_upstream" => "main_checkout_sync_no_upstream",
            _ => reason.map_or("main_checkout_sync_held", SyncReason::counter),
        },
        Duration::ZERO,
    );
    if result == "advanced"
        && let Some(reason) = reason
    {
        crate::phase_telemetry::add(reason.counter(), Duration::ZERO);
    }
    let mut details = serde_json::json!({
        "trigger": trigger,
        "result": result,
        "reason": reason.map(SyncReason::as_str),
        "commits_advanced": commits,
        "behind": attempt.observed.behind,
        "local_changes": attempt.observed.local_changes,
        "broker_paths_ignored": attempt.observed.broker_paths_ignored,
        "overlap_check_ms": attempt.overlap_check.map(|d| d.as_millis() as u64),
        "fast_forward_ms": attempt.fast_forward.map(|d| d.as_millis() as u64),
    });
    if let (Some(details), Some(extra)) = (details.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            details.insert(key.clone(), value.clone());
        }
    }
    crate::phase_telemetry::attach("main_checkout_sync", details);
}

/// The attempt the everyday commands make before they run in the primary
/// checkout: no fetch, no lock wait, at most one bounded step. `status` is
/// read-only and moves only a clean checkout, as before; the mutating
/// commands also move one with unrelated local changes. Records the result
/// when the broker database exists and returns the attempt for the caller.
pub(crate) fn foreground_attempt(checkout: &GitRepo, main_root: &Path, trigger: &str) -> Attempt {
    let (config, _) = load_config(main_root);
    let allow_dirty = trigger != "broker.status";
    let attempt = attempt(
        checkout,
        main_root,
        AttemptOptions::foreground(&config, allow_dirty),
    );
    record_attempt_telemetry(&attempt, trigger, serde_json::json!({}));
    let database_exists = crate::broker_db_path(main_root).is_ok_and(|db| db.exists());
    if database_exists && let Ok(mut store) = crate::BrokerStore::open_in_repo(main_root) {
        if let SyncOutcome::Advanced { from, to, .. } = &attempt.outcome {
            note_adopted_sessions(&mut store, checkout, main_root, from, to);
        }
        let state = apply_attempt(
            load_state(&store).unwrap_or_default(),
            &attempt,
            trigger,
            crate::clock::epoch_ms(),
        );
        save_state(&store, &state);
    }
    attempt
}
