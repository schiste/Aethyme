//! Computing operation statistics from the store.

use super::*;

pub(crate) fn from_store(
    store: &BrokerStore,
    repository: Option<&str>,
    limit: u32,
) -> Result<OperationStats, crate::BrokerError> {
    if limit == 0 || limit > MAX_OPERATION_STATS_LIMIT {
        return Err(crate::BrokerError::InvalidOperationHistoryLimit {
            limit,
            maximum: MAX_OPERATION_STATS_LIMIT,
        });
    }
    let page = store.operation_history(&OperationHistoryQuery {
        limit,
        repository: repository.map(str::to_owned),
        ..OperationHistoryQuery::default()
    })?;

    let mut samples = Vec::new();
    let mut ref_stats = RefDeterminationStats::default();
    let mut ref_determination_values = Vec::new();
    let mut observed_timing = 0usize;
    let mut lane_decisions = NarrowLaneDecisionCounts::default();
    let mut lane_decisions_by_kind = BTreeMap::<String, NarrowLaneDecisionCounts>::new();
    for operation in &page.operations {
        let timing = operation_timing(operation);
        if operation_kind(operation) == "gh.pr.merge" {
            ref_stats.pr_merge_operation_count += 1;
            match timing
                .as_ref()
                .and_then(|timing| timing.ref_determination_ms)
            {
                Some(duration_ms) => {
                    ref_stats.measured_count += 1;
                    if timing
                        .as_ref()
                        .and_then(|timing| timing.ref_determination_succeeded)
                        .unwrap_or(false)
                    {
                        ref_stats.succeeded_count += 1;
                    } else {
                        ref_stats.failed_count += 1;
                    }
                    ref_determination_values.push(duration_ms);
                }
                None => ref_stats.unmeasured_count += 1,
            }
        }

        let Some(timing) = timing else {
            continue;
        };
        if let Some((kind, reason)) = &timing.narrow_lane {
            lane_decisions.count(reason.as_deref());
            lane_decisions_by_kind
                .entry(kind.clone())
                .or_default()
                .count(reason.as_deref());
        }
        let (Some(wait_started_at), Some(acquired_at), Some(released_at)) = (
            timing.wait_started_at,
            timing.acquired_at,
            timing.released_at,
        ) else {
            continue;
        };
        let Some(queue_wait_ms) = timing.queue_wait_ms else {
            continue;
        };
        let lock_hold_ms = timing
            .lock_hold_ms
            .or_else(|| released_at.checked_sub(acquired_at))
            .unwrap_or_default();
        if queue_wait_ms < 0 || lock_hold_ms < 0 || released_at < acquired_at {
            continue;
        }
        observed_timing += 1;
        samples.push(Sample {
            operation_id: operation.id,
            kind: operation_kind(operation),
            wait_started_at,
            acquired_at,
            released_at,
            queue_wait_ms,
            lock_hold_ms,
            hooks_outside_lock: timing.hooks_outside_lock,
            session_branch_lane: session_branch_scope(&operation.scope).is_some(),
            lock_key: timing.lock_key,
        });
    }

    let lock_hold_values: Vec<i64> = samples.iter().map(|sample| sample.lock_hold_ms).collect();
    let queue_wait_values: Vec<i64> = samples.iter().map(|sample| sample.queue_wait_ms).collect();
    let queue_depth_values = queue_depths(&samples);

    let mut by_kind = BTreeMap::<String, (Vec<i64>, Vec<i64>)>::new();
    let mut hooks_hold = Vec::new();
    let mut hooks_wait = Vec::new();
    let mut narrow_hold = Vec::new();
    let mut narrow_wait = Vec::new();
    let mut session_branch_samples = 0usize;
    for sample in &samples {
        if sample.lock_key.contains("::") {
            narrow_hold.push(sample.lock_hold_ms);
            narrow_wait.push(sample.queue_wait_ms);
            if sample.session_branch_lane {
                session_branch_samples += 1;
            }
        }
        let entry = by_kind.entry(sample.kind.clone()).or_default();
        entry.0.push(sample.lock_hold_ms);
        entry.1.push(sample.queue_wait_ms);
        if sample.hooks_outside_lock {
            hooks_hold.push(sample.lock_hold_ms);
            hooks_wait.push(sample.queue_wait_ms);
        }
    }
    let by_kind = by_kind
        .into_iter()
        .map(|(kind, (holds, waits))| OperationKindStats {
            kind,
            sample_count: holds.len(),
            lock_hold_ms: distribution(holds),
            queue_wait_ms: distribution(waits),
        })
        .collect();

    let unrelated_contention = unrelated_contention(&samples, &page.operations);
    ref_stats.duration_ms = distribution(ref_determination_values);

    Ok(OperationStats {
        schema_version: OPERATION_STATS_SCHEMA_VERSION,
        repository: repository.map(str::to_owned),
        history_limit: limit,
        history_truncated: page.next_before_id.is_some(),
        observed_operations: page.operations.len(),
        measured_operations: observed_timing,
        unmeasured_operations: page.operations.len().saturating_sub(observed_timing),
        lock_hold_ms: distribution(lock_hold_values),
        queue_wait_ms: distribution(queue_wait_values),
        queue_depth: queue_depth_distribution(queue_depth_values),
        by_kind,
        hooks_outside_lock: HooksOutsideLockStats {
            sample_count: hooks_hold.len(),
            lock_hold_ms: distribution(hooks_hold),
            queue_wait_ms: distribution(hooks_wait),
        },
        unrelated_contention,
        narrow_lanes: NarrowLaneStats {
            sample_count: narrow_hold.len(),
            session_branch_sample_count: session_branch_samples,
            lock_hold_ms: distribution(narrow_hold),
            queue_wait_ms: distribution(narrow_wait),
            taken_count: lane_decisions.taken_count,
            unavailable_count: lane_decisions.unavailable_count,
            unavailable_by_reason: lane_decisions.unavailable_by_reason,
            by_kind: lane_decisions_by_kind,
        },
        pr_merge_ref_determination: ref_stats,
        interpretation: concat!(
            "Samples are completed operations with broker timing data. ",
            "Unrelated contention counts only waits where both operations ",
            "name disjoint, known scopes; repository-wide or unknown targets ",
            "are excluded. Narrow lanes count writes that held a resource lane ",
            "instead of the repository-wide key; their taken and unavailable ",
            "counts, by reason code, come from each row's recorded lane decision. ",
            "queue_wait_ms is the whole wait for every lock a write passed. ",
            "Enable coordination.measure_pr_merge_ref to measure ",
            "the provider read that would determine a pull request's base ref."
        )
        .into(),
    })
}
