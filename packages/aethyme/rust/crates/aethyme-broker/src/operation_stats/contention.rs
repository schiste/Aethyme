//! Waiting between unrelated operations.

use super::*;

pub(super) fn queue_depth_distribution(values: Vec<usize>) -> OperationQueueDepthStats {
    if values.is_empty() {
        return OperationQueueDepthStats::default();
    }
    let mut values = values;
    values.sort_unstable();
    let p = |percentile: usize| {
        let rank = (values.len() * percentile).div_ceil(100).max(1) - 1;
        values.get(rank).copied()
    };
    OperationQueueDepthStats {
        sample_count: values.len(),
        p50: p(50),
        p99: p(99),
        max: values.last().copied(),
    }
}

pub(super) fn unrelated_contention(
    samples: &[Sample],
    operations: &[CoordinatedOperation],
) -> UnrelatedContentionStats {
    let by_id = operations
        .iter()
        .map(|operation| (operation.id, operation))
        .collect::<BTreeMap<_, _>>();
    let mut result = UnrelatedContentionStats::default();
    for sample in samples.iter().filter(|sample| sample.queue_wait_ms > 0) {
        let Some(holder) = samples
            .iter()
            .filter(|candidate| {
                candidate.operation_id != sample.operation_id
                    && candidate.lock_key == sample.lock_key
                    && candidate.acquired_at <= sample.wait_started_at
                    && candidate.released_at >= sample.wait_started_at
            })
            .max_by_key(|candidate| candidate.acquired_at)
        else {
            continue;
        };
        let (Some(waiting), Some(holding)) = (
            by_id.get(&sample.operation_id),
            by_id.get(&holder.operation_id),
        ) else {
            continue;
        };
        if disjoint_known_scopes(waiting, holding) {
            result.sample_count += 1;
            result.total_queue_wait_ms = result
                .total_queue_wait_ms
                .saturating_add(sample.queue_wait_ms);
            result.max_queue_wait_ms = Some(
                result
                    .max_queue_wait_ms
                    .unwrap_or(sample.queue_wait_ms)
                    .max(sample.queue_wait_ms),
            );
        }
    }
    result
}

pub(super) fn disjoint_known_scopes(
    left: &CoordinatedOperation,
    right: &CoordinatedOperation,
) -> bool {
    if left.effect == OperationEffect::Read || right.effect == OperationEffect::Read {
        return false;
    }
    let left = known_scope(&left.scope);
    let right = known_scope(&right.scope);
    match (left, right) {
        (Some(left), Some(right)) => left != right,
        _ => false,
    }
}
