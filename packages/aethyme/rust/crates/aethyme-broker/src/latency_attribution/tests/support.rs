use super::super::{Bucket, Interval};

const NANOS_PER_MILLISECOND: u64 = 1_000_000;

pub(super) fn interval(
    start_ms: u64,
    end_ms: u64,
    bucket: Bucket,
    thread_id: u64,
    span_id: u64,
    parent_span_id: Option<u64>,
    operation: &'static str,
) -> Interval {
    Interval {
        start_ns: start_ms * NANOS_PER_MILLISECOND,
        end_ns: end_ms * NANOS_PER_MILLISECOND,
        bucket,
        thread_id,
        span_id,
        parent_span_id,
        operation,
    }
}
