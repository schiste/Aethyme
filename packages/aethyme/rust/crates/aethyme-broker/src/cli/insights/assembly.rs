//! Reading the store and computing the report.

use super::*;

/// Read the store and compute the report.
pub(super) fn assemble(
    days: i64,
    session_limit: usize,
    pull_request_limit: usize,
) -> Result<(InsightsReport, attribution::TaskCosts), UsageError> {
    let mut broker = open_read_only()?;
    let root = broker.main_root().to_path_buf();
    let store = broker.store();
    let measured = insights::turn::enabled();
    let _span = measured.then(|| crate::phase_telemetry::span("insights_snapshot"));
    let snapshot = measured.then(|| store.insight_snapshot()).transpose()?;
    let now = crate::clock::epoch_ms();
    let until = if measured { now } else { i64::MAX };

    // `--days 0` means all recorded history, expressed as no window at all —
    // which also leaves every rate unset, because a rate over an unbounded log
    // would divide by however long the database has existed.
    let query = InsightsQuery {
        window: insights::Window::from_last_days(now, days).filter(|_| days > 0),
        session_limit,
        pull_request_limit,
    };

    // Every section covers the same period. The funnel filters sessions by
    // their creation; the gate, cache, coordination and operation figures are
    // counts of things that happened, so they take the window's start directly.
    // Without this, the default 30-day funnel sat beside lifetime gate and
    // coordination figures with nothing saying so.
    let since_ms = query.window.map_or(0, |window| window.from_ms);

    let mut events = Vec::new();
    for prefix in insights::STAGE_EVENT_PREFIXES {
        events.extend(store.insight_events(prefix, since_ms, until)?);
    }
    // Merge events arrive out of order across prefixes; the fold takes the
    // first of each kind by timestamp, so order does not change the answer.
    events.sort_by_key(|event| event.id);
    let session_rows = store.insight_session_rows()?;
    if measured {
        // An impossible early timestamp must not displace a valid first
        // submission or failure when the fold takes the minimum.
        let starts = session_rows
            .iter()
            .map(|row| (row.session_id, row.created_at))
            .collect();
        retain_session_events(&mut events, &starts);
    }
    let folded = insights::fold_events(&events);

    let mut pull_requests: Vec<PullRequestObservation> = store.insight_pull_requests()?;
    if measured {
        pull_requests.retain_mut(|pr| {
            if pr.opened_at.is_some_and(|at| at >= until) {
                return false;
            }
            pr.merged_at = pr
                .merged_at
                .filter(|at| *at < until && pr.opened_at.is_none_or(|opened| opened <= *at));
            true
        });
    }
    let mut stage_times = insights::stage_map(&folded, &pull_requests);
    let activity = store.activity_until(until)?;

    let sessions: Vec<SessionInsightRow> = session_rows
        .into_iter()
        .filter(|row| row.created_at < until)
        .map(|row| {
            if measured && let Some(times) = stage_times.get_mut(&row.session_id) {
                times.retain(|_, at| *at >= row.created_at && *at < until);
            }
            let (active_ms, signals) = activity
                .get(&row.session_id)
                .copied()
                .map_or((None, 0), |(ms, signals)| (Some(ms), signals));
            SessionInsightRow {
                session_id: row.session_id,
                origin: row.origin,
                created_at: row.created_at,
                closed_at: row.closed_at.filter(|ts| *ts < until),
                in_flight: row.in_flight,
                active_ms: active_ms.filter(|ms| !measured || (*ms > 0 && signals > 1)),
                signals,
            }
        })
        .collect();

    // Cache hits are not funnel events, so they are not in `events`: read them
    // on their own. Counting them from the funnel's events would report zero
    // cache hits for every repository.
    let cache_hits = store.insight_events(crate::events::GATE_CACHED, since_ms, until)?;
    let (cached, cached_saved_ms) = cached_gate_totals(&cache_hits);
    let gates_cache_misses = store.insight_cache_misses(since_ms, until)?;

    let (succeeded, failed, outcome_unknown) =
        store.insight_operation_counts_until(since_ms, until)?;

    let input = InsightsInput {
        sessions,
        stage_times,
        failure_times: folded.failures,
        gates: store
            .insight_gate_rows_until(since_ms, until)?
            .into_iter()
            .map(Into::into)
            .collect(),
        gates_cached: cached,
        gates_cache_misses,
        gates_cached_saved_ms: cached_saved_ms,
        pull_requests,
        overlaps_warned: folded.overlaps_warned,
        conflicts_caught_pre_gate: folded.conflicts_caught_pre_gate,
        out_of_lease_writes: folded.out_of_lease_writes,
        operations_succeeded: succeeded,
        operations_failed: failed,
        operations_outcome_unknown: outcome_unknown,
    };

    for kind in [
        crate::events::SESSION_REUSED,
        "session.closed",
        "session.cleaned",
        crate::events::DUPLICATE_WORK_AVOIDED,
    ] {
        events.extend(store.events_after_filtered(0, i64::MAX, Some(kind))?);
    }
    if measured {
        events.extend(store.insight_turn_events(since_ms, until)?);
        events.retain(|event| event.ts < until);
    }
    drop(snapshot);
    drop(_span);
    events.extend(cache_hits);
    events.sort_by_key(|event| (event.ts, event.id));
    let window = measured.then_some(insights::Window {
        from_ms: since_ms,
        until_ms: until,
    });
    let costs = attribution::collect(&root, since_ms, session_limit, &input, &events, window);
    let mut report = insights::report(query, &input);
    if measured
        && (report.coverage.sessions == 0
            || report.funnel.pr_merged != report.coverage.sessions
            || report.coverage.prs_without_open_time > 0
            || report.funnel.registered != report.coverage.sessions)
    {
        report.funnel.per_day = None;
    }
    Ok((report, costs))
}

fn open_read_only() -> Result<crate::Broker, UsageError> {
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    Ok(crate::Broker::open_snapshot(&cwd)?)
}

/// `gate.cached` carries the avoided run's duration in `saved_ms`.
pub(super) fn cached_gate_totals(events: &[crate::types::Event]) -> (u64, i64) {
    let mut count = 0u64;
    let mut saved_ms = 0i64;
    for event in events
        .iter()
        .filter(|e| e.kind == crate::events::GATE_CACHED)
    {
        count += 1;
        saved_ms = saved_ms.saturating_add(
            event
                .payload_json
                .as_deref()
                .and_then(|payload| serde_json::from_str::<serde_json::Value>(payload).ok())
                .and_then(|value| value.get("saved_ms").and_then(|ms| ms.as_i64()))
                .unwrap_or(0),
        );
    }
    (count, saved_ms)
}

fn retain_session_events(
    events: &mut Vec<crate::types::Event>,
    starts: &std::collections::BTreeMap<i64, i64>,
) {
    events.retain(|event| {
        event
            .session_id
            .and_then(|id| starts.get(&id))
            .is_none_or(|start| event.ts >= *start)
    });
}

#[test]
fn insight_fold_uses_earliest_valid_session_event() {
    let mut events = [150, 90, 190]
        .into_iter()
        .map(|ts| crate::types::Event {
            id: ts,
            schema_version: 1,
            ts,
            kind: "merge.submitted".into(),
            session_id: Some(1),
            payload_json: None,
        })
        .collect();
    retain_session_events(&mut events, &[(1, 100)].into_iter().collect());
    let folded = insights::fold_events(&events);
    assert_eq!(folded.stages[&1][&insights::Stage::Submitted], 150);
}
