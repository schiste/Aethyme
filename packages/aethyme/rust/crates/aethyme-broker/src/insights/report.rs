//! Building the insights report.

use super::*;

/// Compute the report.
pub fn report(query: InsightsQuery, input: &InsightsInput) -> InsightsReport {
    let measured = turn::enabled();
    let mut accumulator = FunnelAccumulator::default();
    let mut coverage = Coverage::default();
    let mut summaries = Vec::with_capacity(input.sessions.len());

    let mut observed_from: Option<i64> = None;
    let mut observed_until: Option<i64> = None;
    let mut observe = |ts: i64| {
        observed_from = Some(observed_from.map_or(ts, |from| from.min(ts)));
        observed_until = Some(observed_until.map_or(ts, |until| until.max(ts)));
    };

    for row in &input.sessions {
        if !query.admits(row.created_at) {
            continue;
        }
        coverage.sessions += 1;
        observe(row.created_at);

        let times = input.stage_times.get(&row.session_id);
        let reached = times
            .map(|stages| {
                Stage::ORDER
                    .iter()
                    .copied()
                    .rfind(|stage| stages.contains_key(stage))
                    .unwrap_or(Stage::Registered)
            })
            .unwrap_or(Stage::Registered);

        if times.is_some_and(|stages| stages.contains_key(&Stage::Registered)) {
            accumulator.funnel.registered += 1;
        }
        for stage in Stage::ORDER {
            if let Some(at) = times.and_then(|stages| stages.get(&stage))
                && query.admits(*at)
            {
                observe(*at);
                match stage {
                    Stage::Registered => {}
                    Stage::Submitted => accumulator.funnel.submitted += 1,
                    Stage::Verified => accumulator.funnel.verified += 1,
                    Stage::Landed => accumulator.funnel.landed += 1,
                    Stage::PullRequestOpened => accumulator.funnel.pr_opened += 1,
                    Stage::PullRequestMerged => accumulator.funnel.pr_merged += 1,
                }
            }
        }

        // Durations are differences between a session's own stages, so they
        // are computed from the session's stage map directly rather than from
        // the windowed counters above: narrowing the window narrows which
        // sessions are counted, never how long one session took.
        if let Some(stages) = times {
            let first = |stage: Stage| stages.get(&stage).copied();
            for (from, to) in [
                (Stage::Registered, Stage::Submitted),
                (Stage::Submitted, Stage::Verified),
                (Stage::Verified, Stage::Landed),
                (Stage::Landed, Stage::PullRequestMerged),
            ] {
                if let (Some(start), Some(end)) = (first(from), first(to))
                    && end >= start
                {
                    accumulator.stage_times(reached, to, end - start);
                }
            }
        }

        // Opening a PR alone does not establish a landing.
        let open_only = measured
            && reached == Stage::PullRequestOpened
            && times.is_none_or(|stages| !stages.contains_key(&Stage::Landed));
        let outcome = resolve_outcome(
            if open_only { Stage::Submitted } else { reached },
            input.failure_times.get(&row.session_id),
            row.in_flight || (open_only && row.closed_at.is_none()),
        );

        match row.active_ms {
            Some(_) => coverage.sessions_with_activity += 1,
            None => coverage.sessions_without_activity += 1,
        }

        // A closed submission without a terminal event has no representable
        // outcome in v1. Keep its coverage and funnel evidence. Only emit
        // summaries for outcomes we can substantiate.
        if outcome == Outcome::Unsubmitted
            && row.closed_at.is_some()
            && matches!(
                reached,
                Stage::Submitted | Stage::Verified | Stage::PullRequestOpened
            )
        {
            continue;
        }
        accumulator.outcomes.record(outcome);

        let wall_clock_ms = row.closed_at.map(|closed| closed - row.created_at);
        let idle_ms = match (wall_clock_ms, row.active_ms) {
            (Some(wall_clock), Some(active)) => Some((wall_clock - active).max(0)),
            _ => None,
        };
        summaries.push(SessionSummary {
            session_id: row.session_id,
            origin: row.origin,
            outcome,
            stage: reached,
            wall_clock_ms,
            active_ms: row.active_ms,
            signals: row.signals,
            idle_ms,
        });
    }

    accumulator.finish();
    accumulator.funnel.per_day = query.window.map(|window| accumulator.rates(window));
    // Read straight from the outcome count rather than derived by subtraction:
    // "never submitted" is its own fact, and deriving it as
    // `total - submitted - in_flight` silently goes negative the moment a live
    // session has already submitted, which is the common case.
    accumulator.funnel.unsubmitted = accumulator.outcomes.unsubmitted;

    let gates = gate_summary(&input.gates);
    let mut observations_by_name: BTreeMap<String, Vec<GateObservation>> = BTreeMap::new();
    for observation in &input.gates {
        observations_by_name
            .entry(observation.gate_name.clone())
            .or_default()
            .push(observation.clone());
    }
    let gates_by_name = observations_by_name
        .into_iter()
        .map(|(name, observations)| (name, gate_summary(&observations)))
        .collect();

    let mut pull_requests: Vec<PullRequestSummary> = Vec::new();
    for observation in &input.pull_requests {
        if observation.opened_at.is_some_and(|at| !query.admits(at))
            || observation.merged_at.is_some_and(|at| !query.admits(at))
        {
            continue;
        }
        match observation.opened_at {
            Some(_) => coverage.prs_with_open_time += 1,
            None => coverage.prs_without_open_time += 1,
        }
        if let Some(opened) = observation.opened_at {
            observe(opened);
        }
        if let Some(merged) = observation.merged_at {
            observe(merged);
        }
        pull_requests.push(PullRequestSummary {
            repository: observation.repository.clone(),
            pr_number: observation.pr_number,
            opened_at: observation.opened_at,
            merged_at: observation.merged_at,
            to_merge_ms: match (observation.opened_at, observation.merged_at) {
                (Some(opened), Some(merged)) if merged >= opened => Some(merged - opened),
                _ => None,
            },
            session_ids: observation.session_ids.clone(),
        });
    }
    pull_requests.sort_by_key(|pr| (pr.merged_at, pr.opened_at, pr.pr_number));

    summaries.sort_by_key(|summary| std::cmp::Reverse(summary.session_id));
    let sessions_total = summaries.len();
    summaries.truncate(query.session_limit);
    let pull_requests_total = pull_requests.len();
    pull_requests.truncate(query.pull_request_limit);

    InsightsReport {
        schema_version: INSIGHTS_SCHEMA_VERSION,
        idle_gap_ms: IDLE_GAP_MS,
        window: query.window,
        observed_from_ms: observed_from,
        observed_until_ms: observed_until,
        coverage,
        funnel: accumulator.funnel,
        outcomes: accumulator.outcomes,
        gates: GateSummary {
            cached: input.gates_cached,
            cache_misses: input.gates_cache_misses,
            cache_hit_rate: (input.gates_cache_misses > 0).then(|| {
                input.gates_cached as f64 / (input.gates_cached + input.gates_cache_misses) as f64
            }),
            cached_saved_ms: input.gates_cached_saved_ms,
            ..gates
        },
        coordination: CoordinationSummary {
            overlaps_warned: input.overlaps_warned,
            conflicts_caught_pre_gate: input.conflicts_caught_pre_gate,
            out_of_lease_writes: input.out_of_lease_writes,
            environment_failures: input
                .gates
                .iter()
                .filter(|gate| gate.failure_class.as_deref() == Some("environment"))
                .count() as u64,
            resource_contention_failures: input
                .gates
                .iter()
                .filter(|gate| gate.failure_class.as_deref() == Some("resource_contention"))
                .count() as u64,
            timeout_failures: input
                .gates
                .iter()
                .filter(|gate| gate.failure_class.as_deref() == Some("timeout"))
                .count() as u64,
        },
        operations: OperationSummary {
            succeeded: input.operations_succeeded,
            failed: input.operations_failed,
            outcome_unknown: input.operations_outcome_unknown,
        },
        gates_by_name,
        sessions_total,
        sessions_truncated: sessions_total > summaries.len(),
        pull_requests_total,
        pull_requests_truncated: pull_requests_total > pull_requests.len(),
        sessions: summaries,
        pull_requests,
    }
}

/// Decide how a session's work ended.
///
/// Landing wins over every stopping event, because a session that was rejected
/// once and landed on a later attempt did land, and counting it as rejected
/// would understate the pipeline on exactly the sessions that needed a retry —
/// the ones whose first attempt was wrong.
///
/// Among stopping events, the *earliest* is the outcome: work that conflicted
/// and was then superseded never got as far as being superseded.
fn resolve_outcome(
    reached: Stage,
    failures: Option<&BTreeMap<Outcome, i64>>,
    in_flight: bool,
) -> Outcome {
    if matches!(
        reached,
        Stage::Landed | Stage::PullRequestOpened | Stage::PullRequestMerged
    ) {
        return Outcome::Landed;
    }
    match failures.and_then(|failures| {
        failures
            .iter()
            .min_by_key(|(_, at)| **at)
            .map(|(outcome, _)| *outcome)
    }) {
        Some(outcome) => outcome,
        None if in_flight => Outcome::InFlight,
        None => Outcome::Unsubmitted,
    }
}

/// Fold gate observations into one summary.
fn gate_summary(observations: &[GateObservation]) -> GateSummary {
    let mut execute = Vec::new();
    let mut wait = Vec::new();
    let mut first_output = Vec::new();
    let mut passed = 0u64;

    let mut runs = 0u64;
    for observation in observations {
        // The store reports a wait without an execution for a gate
        // stopped before spawn. Historical cancellation markers have neither.
        if matches!(observation.status, "error" | "cancelled")
            && observation.duration_ms.is_none()
            && observation.wait_duration_ms.is_some()
        {
            continue;
        }
        runs += 1;
        if observation.status == "pass" {
            passed += 1;
        }
        if let Some(duration) = observation.duration_ms {
            execute.push(duration);
        }
        if let Some(waited) = observation.wait_duration_ms {
            wait.push(waited);
        }
        if let Some(startup) = observation.first_output_ms {
            first_output.push(startup);
        }
    }

    GateSummary {
        runs,
        passed,
        cached: 0,
        cache_misses: 0,
        cache_hit_rate: None,
        pass_rate: (runs > 0).then(|| passed as f64 / runs as f64),
        execute_ms: DurationSummary::from_values(execute),
        wait_ms: DurationSummary::from_values(wait),
        first_output_ms: DurationSummary::from_values(first_output),
        cached_saved_ms: 0,
    }
}
