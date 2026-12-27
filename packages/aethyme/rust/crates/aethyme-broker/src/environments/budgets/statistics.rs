//! Percentiles, trend and status of one metric.

use super::{MIN_TREND_VALUES, MetricReport, Trend};

/// Nearest-rank percentile of `values` (unsorted), `None` when empty.
pub fn percentile(values: &[f64], fraction: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = ((fraction * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    Some(sorted[rank - 1])
}

fn trend(values: &[f64]) -> Option<Trend> {
    if values.len() < MIN_TREND_VALUES {
        return None;
    }
    let (older, newer) = values.split_at(values.len() / 2);
    let older_p50 = percentile(older, 0.5)?;
    let newer_p50 = percentile(newer, 0.5)?;
    let change_pct = if older_p50 > 0.0 {
        ((newer_p50 - older_p50) / older_p50 * 1000.0).round() / 10.0
    } else {
        0.0
    };
    Some(Trend {
        older_p50,
        newer_p50,
        change_pct,
    })
}

fn status(budget: Option<u64>, p50: Option<f64>, p95: Option<f64>) -> &'static str {
    match (budget, p50, p95) {
        (_, None, _) | (_, _, None) => "no-data",
        (None, _, _) => "no-budget",
        (Some(budget), _, Some(p95)) if p95 <= budget as f64 => "ok",
        (Some(budget), Some(p50), _) if p50 <= budget as f64 => "watch",
        _ => "over",
    }
}

pub(super) fn metric(
    name: String,
    unit: &'static str,
    budget: Option<u64>,
    values: &[f64],
    failures: usize,
) -> MetricReport {
    let p50 = percentile(values, 0.5);
    let p95 = percentile(values, 0.95);
    MetricReport {
        status: status(budget, p50, p95),
        metric: name,
        unit,
        budget,
        count: values.len(),
        failures,
        p50,
        p95,
        latest: values.last().copied(),
        trend: trend(values),
    }
}
