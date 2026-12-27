//! Statistics over coordinated operations, as text.

use super::*;

pub(in super::super) fn render_operation_stats(report: &crate::OperationStats) {
    let repository = report.repository.as_deref().unwrap_or("all repositories");
    out!("Coordination statistics for {repository}:");
    out!(
        "  observed: {} (measured: {}, unmeasured: {}, history truncated: {})",
        report.observed_operations,
        report.measured_operations,
        report.unmeasured_operations,
        if report.history_truncated {
            "yes"
        } else {
            "no"
        },
    );
    render_timing_distribution("lock hold", &report.lock_hold_ms);
    render_timing_distribution("queue wait", &report.queue_wait_ms);
    out!(
        "  queue depth: {} samples, p50 {}, p99 {}, max {}",
        report.queue_depth.sample_count,
        format_optional_usize(report.queue_depth.p50),
        format_optional_usize(report.queue_depth.p99),
        format_optional_usize(report.queue_depth.max),
    );
    out!(
        "  known unrelated contention: {} waits, {}ms total, max {}ms",
        report.unrelated_contention.sample_count,
        report.unrelated_contention.total_queue_wait_ms,
        format_optional_ms(report.unrelated_contention.max_queue_wait_ms),
    );
    out!(
        "  narrow lanes: {} samples ({} session branch)",
        report.narrow_lanes.sample_count,
        report.narrow_lanes.session_branch_sample_count,
    );
    render_timing_distribution("    narrow lock hold", &report.narrow_lanes.lock_hold_ms);
    render_timing_distribution("    narrow queue wait", &report.narrow_lanes.queue_wait_ms);
    out!(
        "    lane decisions: {} taken, {} unavailable{}",
        report.narrow_lanes.taken_count,
        report.narrow_lanes.unavailable_count,
        if report.narrow_lanes.unavailable_by_reason.is_empty() {
            String::new()
        } else {
            format!(
                " ({})",
                report
                    .narrow_lanes
                    .unavailable_by_reason
                    .iter()
                    .map(|(reason, count)| format!("{reason}: {count}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        },
    );
    out!(
        "  hooks outside lock: {} samples",
        report.hooks_outside_lock.sample_count
    );
    render_timing_distribution(
        "    hook lock hold",
        &report.hooks_outside_lock.lock_hold_ms,
    );
    render_timing_distribution(
        "    hook queue wait",
        &report.hooks_outside_lock.queue_wait_ms,
    );
    let ref_stats = &report.pr_merge_ref_determination;
    out!(
        "  pr merge ref determination: {} measured ({} succeeded, {} failed), {} unmeasured",
        ref_stats.measured_count,
        ref_stats.succeeded_count,
        ref_stats.failed_count,
        ref_stats.unmeasured_count,
    );
    render_timing_distribution("    ref determination", &ref_stats.duration_ms);
    if !report.by_kind.is_empty() {
        out!("  by operation kind:");
        for kind in &report.by_kind {
            out!(
                "    {} ({} samples): hold p50 {}, p99 {}; wait p50 {}, p99 {}",
                kind.kind,
                kind.sample_count,
                format_optional_ms(kind.lock_hold_ms.p50_ms),
                format_optional_ms(kind.lock_hold_ms.p99_ms),
                format_optional_ms(kind.queue_wait_ms.p50_ms),
                format_optional_ms(kind.queue_wait_ms.p99_ms),
            );
        }
    }
    out!("  note: {}", report.interpretation);
}

pub(in super::super) fn render_timing_distribution(
    label: &str,
    distribution: &crate::OperationTimingDistribution,
) {
    out!(
        "  {label}: {} samples, total {}ms, p50 {}, p99 {}, max {}",
        distribution.sample_count,
        distribution.total_ms,
        format_optional_ms(distribution.p50_ms),
        format_optional_ms(distribution.p99_ms),
        format_optional_ms(distribution.max_ms),
    );
}

pub(in super::super) fn format_optional_ms(value: Option<i64>) -> String {
    value
        .map(|value| format!("{value}ms"))
        .unwrap_or_else(|| "n/a".into())
}

pub(in super::super) fn format_optional_usize(value: Option<usize>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| "n/a".into())
}
