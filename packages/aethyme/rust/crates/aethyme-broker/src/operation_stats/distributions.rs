//! Kinds, distributions and queue depths.

use super::*;

pub(super) fn operation_kind(operation: &CoordinatedOperation) -> String {
    let Ok(command) = serde_json::from_str::<Vec<String>>(&operation.command_json) else {
        return format!("{}.unknown", operation.provider.as_str());
    };
    let mut index = 1;
    if operation.provider == OperationProvider::Git {
        while command.get(index).map(String::as_str) == Some("-C") {
            index += 2;
        }
    }
    let command_name = command.get(index).map(String::as_str).unwrap_or("unknown");
    let action = command.get(index + 1).map(String::as_str);
    match operation.provider {
        OperationProvider::Git => format!("git.{command_name}"),
        OperationProvider::Github => match action {
            Some(action) if command_name != "api" => format!("gh.{command_name}.{action}"),
            _ => format!("gh.{command_name}"),
        },
    }
}

pub(super) fn distribution(mut values: Vec<i64>) -> OperationTimingDistribution {
    values.sort_unstable();
    let sample_count = values.len();
    let total_ms = values.iter().copied().sum();
    OperationTimingDistribution {
        sample_count,
        total_ms,
        p50_ms: percentile(&values, 50),
        p99_ms: percentile(&values, 99),
        max_ms: values.last().copied(),
    }
}

fn percentile(values: &[i64], percentile: usize) -> Option<i64> {
    if values.is_empty() {
        return None;
    }
    let rank = (values.len() * percentile).div_ceil(100).max(1) - 1;
    values.get(rank).copied()
}

pub(super) fn queue_depths(samples: &[Sample]) -> Vec<usize> {
    samples
        .iter()
        .filter(|sample| sample.queue_wait_ms > 0)
        .map(|sample| {
            samples
                .iter()
                .filter(|other| {
                    other.lock_key == sample.lock_key
                        && other.queue_wait_ms > 0
                        && other.wait_started_at < sample.wait_started_at
                        && other.acquired_at > sample.wait_started_at
                })
                .count()
                + 1
        })
        .collect()
}
