//! Disjoint wall-clock attribution of a command.

use super::*;

impl Recorder {
    /// Disjoint wall-clock attribution. Queue wait takes precedence over a
    /// containing child span (which can also include the spawn-lock wait).
    pub(crate) fn attribution(&self, started: Instant, ended: Instant) -> serde_json::Value {
        let accumulated = self.0.lock().unwrap_or_else(|error| error.into_inner());
        let endpoints = accumulated
            .intervals
            .iter()
            .filter_map(|&(from, to, child)| {
                let from = from.max(started);
                let to = to.min(ended);
                (from < to).then_some([(from, child, 1), (to, child, -1)])
            })
            .flatten();
        let mut endpoints: Vec<_> = endpoints.collect();
        endpoints.sort_unstable();
        let mut child_count = 0;
        let mut queue_count = 0;
        let mut child = Duration::ZERO;
        let mut queue = Duration::ZERO;
        let mut previous = started;
        for (at, is_child, change) in endpoints {
            if queue_count > 0 {
                queue += at - previous;
            } else if child_count > 0 {
                child += at - previous;
            }
            if is_child {
                child_count += change;
            } else {
                queue_count += change;
            }
            previous = at;
        }
        let elapsed = ended.saturating_duration_since(started);
        let wall_ms = elapsed.as_millis() as u64;
        let child_ms = child.as_millis() as u64;
        let queue_ms = queue.as_millis() as u64;
        let retries = accumulated
            .totals
            .get("push_remote_tip_redecided")
            .map_or(0, |span| span.count);
        let mut attribution = serde_json::json!({
            "schema_version": 1,
            "child_command_ms": child_ms,
            "queue_wait_ms": queue_ms,
            "broker_and_unattributed_ms": wall_ms - queue_ms - child_ms,
            "retries": retries,
        });
        if accumulated.latency_enabled {
            let elapsed_ns = duration_nanos(elapsed);
            let mut intervals: Vec<_> = accumulated
                .latency_intervals
                .iter()
                .map(|interval| crate::latency_attribution::Interval {
                    start_ns: monotonic_offset_ns(started, interval.started),
                    end_ns: monotonic_offset_ns(started, interval.ended),
                    bucket: interval.bucket,
                    thread_id: interval.thread_id,
                    span_id: interval.span_id,
                    parent_span_id: interval.parent_span_id,
                    operation: interval.name,
                })
                .collect();
            let mut span_count = accumulated.latency_span_count;
            let mut censored_spans = accumulated.latency_censored_spans;
            let mut dropped_spans = accumulated.latency_dropped_spans;
            for (id, span) in &accumulated.open {
                let Some(thread_id) = span.thread_id else {
                    continue;
                };
                span_count = span_count.saturating_add(1);
                censored_spans = censored_spans.saturating_add(1);
                if intervals.len() >= crate::latency_attribution::MAX_RECORDED_SPANS {
                    dropped_spans = dropped_spans.saturating_add(1);
                    continue;
                }
                intervals.push(crate::latency_attribution::Interval {
                    start_ns: monotonic_offset_ns(started, span.started),
                    end_ns: monotonic_offset_ns(started, ended),
                    bucket: span.bucket,
                    thread_id,
                    span_id: *id,
                    parent_span_id: span.parent_span_id,
                    operation: span.name,
                });
            }
            let report = crate::latency_attribution::attribute(
                elapsed_ns,
                &intervals,
                span_count,
                censored_spans,
                dropped_spans,
                retries,
            );
            let critical_path_intervals = report
                .critical_path_intervals
                .iter()
                .map(|interval| {
                    let mut fields = serde_json::Map::new();
                    fields.insert(
                        "bucket".into(),
                        interval
                            .bucket
                            .map_or("unknown", crate::latency_attribution::Bucket::key)
                            .into(),
                    );
                    fields.insert("start_us".into(), (interval.start_ns / 1_000).into());
                    fields.insert("end_us".into(), (interval.end_ns / 1_000).into());
                    if let Some(operation) = interval.operation {
                        fields.insert("operation".into(), operation.into());
                    }
                    if let Some(span_id) = interval.span_id {
                        fields.insert("span_id".into(), span_id.into());
                    }
                    if let Some(parent_span_id) = interval.parent_span_id {
                        fields.insert("parent_span_id".into(), parent_span_id.into());
                    }
                    serde_json::Value::Object(fields)
                })
                .collect::<Vec<_>>();
            if let serde_json::Value::Object(fields) = &mut attribution {
                fields.insert(
                    "latency_attribution".into(),
                    serde_json::json!({
                        "schema_version": 1,
                        "elapsed_ms": report.elapsed_ms,
                        "exclusive_wall_ms": report.exclusive_wall_ms,
                        "parallel_work_ms": report.parallel_work_ms,
                        "critical_path_intervals": critical_path_intervals,
                        "critical_path_intervals_truncated": report.critical_path_intervals_truncated,
                        "span_count": report.span_count,
                        "censored_spans": report.censored_spans,
                        "dropped_spans": report.dropped_spans,
                        "unknown_fraction_ppm": report.unknown_fraction_ppm,
                        "retries": report.retries,
                        "pressure_evidence": {
                            "host_cpu": "unknown",
                            "host_memory": "unknown",
                            "host_io": "unknown",
                        },
                    }),
                );
            }
        }
        attribution
    }
}
