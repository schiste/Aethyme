use std::collections::BTreeMap;

use super::MAX_CRITICAL_PATH_INTERVALS;
use super::bucket::Bucket;

const NANOS_PER_MILLISECOND: u64 = 1_000_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Interval {
    pub(crate) start_ns: u64,
    pub(crate) end_ns: u64,
    pub(crate) bucket: Bucket,
    pub(crate) thread_id: u64,
    pub(crate) span_id: u64,
    pub(crate) parent_span_id: Option<u64>,
    pub(crate) operation: &'static str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PathInterval {
    pub(crate) bucket: Option<Bucket>,
    pub(crate) operation: Option<&'static str>,
    pub(crate) span_id: Option<u64>,
    pub(crate) parent_span_id: Option<u64>,
    pub(crate) start_ns: u64,
    pub(crate) end_ns: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Report {
    pub(crate) elapsed_ms: u64,
    pub(crate) exclusive_wall_ms: BTreeMap<&'static str, u64>,
    pub(crate) parallel_work_ms: u64,
    pub(crate) critical_path_intervals: Vec<PathInterval>,
    pub(crate) critical_path_intervals_truncated: bool,
    pub(crate) span_count: u64,
    pub(crate) censored_spans: u64,
    pub(crate) dropped_spans: u64,
    pub(crate) unknown_fraction_ppm: Option<u64>,
    pub(crate) retries: u64,
}

#[derive(Clone, Copy)]
struct Event {
    at: u64,
    interval: usize,
    opening: bool,
}

/// Partition the command's monotonic wall interval by the most specific
/// observed span. A gap or a capped recorder is unknown; overlapping work on
/// distinct threads is reported separately and never added to wall buckets.
pub(crate) fn attribute(
    elapsed_ns: u64,
    intervals: &[Interval],
    span_count: u64,
    censored_spans: u64,
    dropped_spans: u64,
    retries: u64,
) -> Report {
    let elapsed_ms = elapsed_ns / NANOS_PER_MILLISECOND;
    let mut bounded = Vec::with_capacity(intervals.len());
    for interval in intervals {
        let start_ns = interval.start_ns.min(elapsed_ns);
        let end_ns = interval.end_ns.min(elapsed_ns);
        if start_ns < end_ns {
            bounded.push(Interval {
                start_ns,
                end_ns,
                ..*interval
            });
        }
    }

    let mut events = Vec::with_capacity(bounded.len().saturating_mul(2));
    for (index, interval) in bounded.iter().enumerate() {
        events.push(Event {
            at: interval.start_ns,
            interval: index,
            opening: true,
        });
        events.push(Event {
            at: interval.end_ns,
            interval: index,
            opening: false,
        });
    }
    events.sort_by_key(|event| (event.at, event.opening, event.interval));

    let mut active = Vec::<usize>::new();
    let mut exclusive_ns = BTreeMap::<&'static str, u64>::new();
    let mut parallel_work_ns = 0u64;
    let mut path = Vec::<PathInterval>::new();
    let mut cursor = 0usize;
    let mut previous = 0u64;

    while cursor < events.len() {
        let at = events[cursor].at;
        if previous < at {
            account_segment(
                previous,
                at,
                &active,
                &bounded,
                &mut exclusive_ns,
                &mut parallel_work_ns,
                &mut path,
            );
        }
        while cursor < events.len() && events[cursor].at == at {
            let event = events[cursor];
            if event.opening {
                active.push(event.interval);
            } else {
                active.retain(|index| *index != event.interval);
            }
            cursor += 1;
        }
        previous = at;
    }
    if previous < elapsed_ns {
        account_segment(
            previous,
            elapsed_ns,
            &active,
            &bounded,
            &mut exclusive_ns,
            &mut parallel_work_ns,
            &mut path,
        );
    }

    let mut exclusive_wall_ms = BTreeMap::new();
    if dropped_spans == 0 {
        let mut known_ms = 0u64;
        for (bucket, nanos) in exclusive_ns {
            let millis = nanos / NANOS_PER_MILLISECOND;
            known_ms = known_ms.saturating_add(millis);
            exclusive_wall_ms.insert(bucket, millis);
        }
        // The remainder includes uninstrumented time and millisecond rounding
        // loss, and makes the wall partition reconcile exactly.
        exclusive_wall_ms.insert("unknown", elapsed_ms.saturating_sub(known_ms));
    } else {
        // When the recorder cap is reached, operation-level coverage is no
        // longer representative. Preserve the observed interval sample but
        // do not claim a partial partition is complete.
        exclusive_wall_ms.insert("unknown", elapsed_ms);
    }

    let parallel_work_ms = parallel_work_ns / NANOS_PER_MILLISECOND;
    let unknown_ms = exclusive_wall_ms
        .get("unknown")
        .copied()
        .unwrap_or(elapsed_ms);
    let unknown_fraction_ppm = (elapsed_ms > 0)
        .then(|| ((unknown_ms as u128 * 1_000_000) / elapsed_ms as u128).min(1_000_000) as u64);
    let critical_path_intervals_truncated = path.len() > MAX_CRITICAL_PATH_INTERVALS;
    path.truncate(MAX_CRITICAL_PATH_INTERVALS);

    Report {
        elapsed_ms,
        exclusive_wall_ms,
        parallel_work_ms,
        critical_path_intervals: path,
        critical_path_intervals_truncated,
        span_count,
        censored_spans,
        dropped_spans,
        unknown_fraction_ppm,
        retries,
    }
}

fn account_segment(
    start_ns: u64,
    end_ns: u64,
    active: &[usize],
    intervals: &[Interval],
    exclusive_ns: &mut BTreeMap<&'static str, u64>,
    parallel_work_ns: &mut u64,
    path: &mut Vec<PathInterval>,
) {
    let elapsed = end_ns.saturating_sub(start_ns);
    if elapsed == 0 {
        return;
    }
    let selected = active.iter().copied().max_by_key(|index| {
        let interval = intervals[*index];
        (
            interval.bucket.priority(),
            interval.start_ns,
            interval.span_id,
        )
    });
    let bucket = selected.map(|index| intervals[index].bucket);
    if let Some(bucket) = bucket {
        let value = exclusive_ns.entry(bucket.key()).or_default();
        *value = value.saturating_add(elapsed);
    }

    let mut threads: Vec<u64> = active
        .iter()
        .map(|index| intervals[*index].thread_id)
        .collect();
    threads.sort_unstable();
    threads.dedup();
    if threads.len() > 1 {
        *parallel_work_ns =
            parallel_work_ns.saturating_add(elapsed.saturating_mul((threads.len() - 1) as u64));
    }

    let (operation, span_id, parent_span_id) = selected.map_or((None, None, None), |index| {
        let interval = intervals[index];
        (
            Some(interval.operation),
            Some(interval.span_id),
            interval.parent_span_id,
        )
    });
    let next = PathInterval {
        bucket,
        operation,
        span_id,
        parent_span_id,
        start_ns,
        end_ns,
    };
    if let Some(last) = path.last_mut()
        && last.bucket == next.bucket
        && last.operation == next.operation
        && last.span_id == next.span_id
        && last.parent_span_id == next.parent_span_id
        && last.end_ns == next.start_ns
    {
        last.end_ns = next.end_ns;
    } else {
        path.push(next);
    }
}
