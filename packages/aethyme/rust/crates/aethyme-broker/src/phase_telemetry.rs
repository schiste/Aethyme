//! Where a command's time went, recorded from wherever the work happens.
//!
//! A command's metric line used to carry phases only when its CLI entry point
//! assembled them by hand, so the commands nobody had instrumented (`status`,
//! `agents`, `finish`, `sync`, `cleanup`, `prepare`, `leases claim`, `git`,
//! `gh`: 22% of calls and 38% of recorded time on 2026-11-11) reported a duration and
//! nothing else. Spans opened here need no plumbing: the command runner
//! installs a recorder, any code on the command's threads adds to it, and the
//! runner writes what accumulated.
//!
//! Spans are totals, not a partition. They nest (a `lease_refresh` contains
//! `subprocess_git` time) and worker threads add to the same total, so a span
//! can exceed the command's wall time and spans must not be summed.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
struct Totals {
    micros: u64,
    count: u64,
}

#[derive(Clone, Copy)]
struct OpenSpanState {
    name: &'static str,
    started: Instant,
    thread_id: Option<u64>,
    parent_span_id: Option<u64>,
    bucket: crate::latency_attribution::Bucket,
}

#[derive(Clone, Copy)]
struct RecordedInterval {
    name: &'static str,
    started: Instant,
    ended: Instant,
    thread_id: u64,
    span_id: u64,
    parent_span_id: Option<u64>,
    bucket: crate::latency_attribution::Bucket,
}

#[derive(Clone, Default)]
struct Accumulated {
    totals: BTreeMap<&'static str, Totals>,
    attachments: BTreeMap<&'static str, serde_json::Value>,
    intervals: Vec<(Instant, Instant, bool)>,
    distinct: BTreeMap<&'static str, BTreeSet<i64>>,
    /// Spans opened and not yet dropped, by opening order: what an
    /// interrupted command was doing, and since when.
    open: BTreeMap<u64, OpenSpanState>,
    next_open: u64,
    latency_enabled: bool,
    latency_intervals: Vec<RecordedInterval>,
    latency_span_count: u64,
    latency_dropped_spans: u64,
    latency_censored_spans: u64,
    thread_ids: HashMap<ThreadId, u64>,
    next_thread_id: u64,
}

impl Accumulated {
    fn thread_key(&mut self, thread_id: ThreadId) -> u64 {
        if let Some(id) = self.thread_ids.get(&thread_id) {
            return *id;
        }
        let id = self.next_thread_id;
        self.next_thread_id = self.next_thread_id.saturating_add(1);
        self.thread_ids.insert(thread_id, id);
        id
    }

    fn parent_for_thread(&self, thread_id: u64) -> Option<u64> {
        self.open
            .iter()
            .filter(|(_, span)| span.thread_id == Some(thread_id))
            .max_by_key(|(id, span)| (span.started, **id))
            .map(|(id, _)| *id)
    }

    fn add_latency_interval(&mut self, interval: RecordedInterval) {
        if !self.latency_enabled {
            return;
        }
        self.latency_span_count = self.latency_span_count.saturating_add(1);
        if self.latency_intervals.len() >= crate::latency_attribution::MAX_RECORDED_SPANS {
            self.latency_dropped_spans = self.latency_dropped_spans.saturating_add(1);
            return;
        }
        self.latency_intervals.push(interval);
    }

    /// See [`add_keyed`]; under the caller's lock, in this recorder.
    fn add_keyed(&mut self, name: &'static str, key: &str, elapsed: Duration) {
        let millis = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
        let object = self
            .attachments
            .entry(name)
            .or_insert_with(|| serde_json::Value::Object(Default::default()));
        if let serde_json::Value::Object(keys) = object {
            let entry = keys
                .entry(key.to_string())
                .or_insert_with(|| serde_json::json!({"count": 0, "total_ms": 0, "max_ms": 0}));
            let read = |entry: &serde_json::Value, field: &str| {
                entry
                    .get(field)
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0)
            };
            let updated = serde_json::json!({
                "count": read(entry, "count").saturating_add(1),
                "total_ms": read(entry, "total_ms").saturating_add(millis),
                "max_ms": read(entry, "max_ms").max(millis),
            });
            *entry = updated;
        }
    }

    fn add(&mut self, name: &'static str, start: Instant, end: Instant) {
        let entry = self.totals.entry(name).or_default();
        entry.micros = entry
            .micros
            .saturating_add(end.saturating_duration_since(start).as_micros() as u64);
        entry.count += 1;
        if matches!(
            name,
            "subprocess_git" | "subprocess_other" | "review_on_push_child_wait"
        ) {
            self.intervals.push((start, end, true));
        } else if matches!(
            name,
            "lifecycle_lock_wait"
                | "lifecycle_lock_promoted_wait"
                | "process_spawn_lock_wait"
                | "repository_write_lock_wait"
                | "install_slot_wait"
                | "shared_cache_wait_exhausted"
                | "shared_cache_waited_for_fill"
                | "operation_outcome_record_wait"
                | "gate_verdict_wait"
                | "broker_db_busy_wait"
        ) {
            self.intervals.push((start, end, false));
        }
    }
}

/// A span still open when a command was interrupted.
#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OpenSpan {
    pub(crate) name: &'static str,
    pub(crate) elapsed: Duration,
}

/// One command's accumulated spans, shared with its worker threads.
#[derive(Clone)]
pub(crate) struct Recorder(Arc<Mutex<Accumulated>>, Option<u64>);

impl Default for Recorder {
    fn default() -> Self {
        let mut accumulated = Accumulated::default();
        accumulated.latency_enabled = crate::latency_attribution::enabled();
        Self(Arc::new(Mutex::new(accumulated)), None)
    }
}

impl Recorder {
    #[cfg(test)]
    fn with_latency_attribution(enabled: bool) -> Self {
        let mut accumulated = Accumulated::default();
        accumulated.latency_enabled = enabled;
        Self(Arc::new(Mutex::new(accumulated)), None)
    }

    fn parent_for_current_thread(&self) -> Option<u64> {
        let Ok(mut accumulated) = self.0.lock() else {
            return self.1;
        };
        if !accumulated.latency_enabled {
            return self.1;
        }
        let thread_id = accumulated.thread_key(std::thread::current().id());
        accumulated.parent_for_thread(thread_id).or(self.1)
    }
}

thread_local! {
    static ACTIVE: std::cell::RefCell<Option<Recorder>> = const { std::cell::RefCell::new(None) };
}

fn duration_nanos(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

fn monotonic_offset_ns(origin: Instant, point: Instant) -> u64 {
    duration_nanos(point.saturating_duration_since(origin))
}

/// Restores the thread's previous recorder when dropped.
pub(crate) struct Installed(Option<Recorder>);

impl Drop for Installed {
    fn drop(&mut self) {
        ACTIVE.with(|active| *active.borrow_mut() = self.0.take());
    }
}

/// Record this thread's spans into `recorder` until the guard drops.
pub(crate) fn install(recorder: Recorder) -> Installed {
    Installed(ACTIVE.with(|active| active.borrow_mut().replace(recorder)))
}

/// The recorder a thread about to hand work to other threads should pass on.
pub(crate) fn active() -> Option<Recorder> {
    ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()
            .map(|recorder| Recorder(recorder.0.clone(), recorder.parent_for_current_thread()))
    })
}

/// Adds its lifetime to the named span when dropped.
pub(crate) struct Span {
    name: &'static str,
    started: Instant,
    /// Where this span is registered as open, so an interrupted command can
    /// say which spans it was inside.
    open: Option<(Recorder, u64)>,
    /// A Git child's subcommand key: on drop the span's time is also added
    /// to the `git_child_by_subcommand` breakdown.
    git_subcommand: Option<&'static str>,
    span_id: Option<u64>,
    thread_id: Option<u64>,
    parent_span_id: Option<u64>,
    bucket: crate::latency_attribution::Bucket,
}

impl Drop for Span {
    fn drop(&mut self) {
        let ended = Instant::now();
        // Registered as open: close it and add its time under one lock, in
        // the recorder it was opened in.
        if let Some((recorder, id)) = self.open.take() {
            if let Ok(mut accumulated) = recorder.0.lock() {
                accumulated.open.remove(&id);
                accumulated.add(self.name, self.started, ended);
                if let Some(thread_id) = self.thread_id {
                    accumulated.add_latency_interval(RecordedInterval {
                        name: self.name,
                        started: self.started,
                        ended,
                        thread_id,
                        span_id: self.span_id.unwrap_or(id),
                        parent_span_id: self.parent_span_id,
                        bucket: self.bucket,
                    });
                }
                // The same recorder and lock as `subprocess_git`, so the
                // breakdown and the total cannot diverge.
                if let Some(key) = self.git_subcommand {
                    accumulated.add_keyed(
                        "git_child_by_subcommand",
                        key,
                        ended.saturating_duration_since(self.started),
                    );
                }
            }
            return;
        }
        record(self.name, self.started, ended);
        if let Some(key) = self.git_subcommand {
            add_keyed(
                "git_child_by_subcommand",
                key,
                ended.saturating_duration_since(self.started),
            );
        }
    }
}

/// Time the enclosing scope as `name`. Free when no command is recording.
pub(crate) fn span(name: &'static str) -> Span {
    let started = Instant::now();
    let open = ACTIVE.with(|active| {
        let recorder = active.borrow().clone()?;
        let (id, thread_id, parent_span_id, bucket) = {
            let mut accumulated = recorder.0.lock().ok()?;
            let id = accumulated.next_open;
            accumulated.next_open += 1;
            let latency_enabled = accumulated.latency_enabled;
            let thread_id = accumulated
                .latency_enabled
                .then(|| accumulated.thread_key(std::thread::current().id()));
            let bucket = if latency_enabled {
                crate::latency_attribution::Bucket::for_operation(name)
            } else {
                crate::latency_attribution::Bucket::BrokerService
            };
            let parent_span_id = thread_id
                .and_then(|thread_id| accumulated.parent_for_thread(thread_id))
                .or(recorder.1);
            accumulated.open.insert(
                id,
                OpenSpanState {
                    name,
                    started,
                    thread_id,
                    parent_span_id,
                    bucket,
                },
            );
            (id, thread_id, parent_span_id, bucket)
        };
        Some((recorder, id, thread_id, parent_span_id, bucket))
    });
    let span_id = open.as_ref().map(|(_, id, _, _, _)| *id);
    let thread_id = open.as_ref().and_then(|(_, _, thread_id, _, _)| *thread_id);
    let parent_span_id = open.as_ref().and_then(|(_, _, _, parent, _)| *parent);
    let bucket = open.as_ref().map_or(
        crate::latency_attribution::Bucket::BrokerService,
        |(_, _, _, _, bucket)| *bucket,
    );
    Span {
        name,
        started,
        open: open.map(|(recorder, id, _, _, _)| (recorder, id)),
        git_subcommand: None,
        span_id,
        thread_id,
        parent_span_id,
        bucket,
    }
}

/// Add one occurrence of `name` lasting `elapsed`.
pub(crate) fn add(name: &'static str, elapsed: Duration) {
    let end = Instant::now();
    record(name, end.checked_sub(elapsed).unwrap_or(end), end);
}

fn record(name: &'static str, start: Instant, end: Instant) {
    ACTIVE.with(|active| {
        if let Some(recorder) = active.borrow().as_ref()
            && let Ok(mut accumulated) = recorder.0.lock()
        {
            accumulated.add(name, start, end);
            if accumulated.latency_enabled {
                let thread_id = accumulated.thread_key(std::thread::current().id());
                let parent_span_id = accumulated.parent_for_thread(thread_id).or(recorder.1);
                let span_id = accumulated.next_open;
                accumulated.next_open = accumulated.next_open.saturating_add(1);
                accumulated.add_latency_interval(RecordedInterval {
                    name,
                    started: start,
                    ended: end,
                    thread_id,
                    span_id,
                    parent_span_id,
                    bucket: crate::latency_attribution::Bucket::for_operation(name),
                });
            }
        }
    });
}

/// Record a duration that was configured or granted (a budget, a reserve,
/// a retry delay), not one that elapsed. It must not go into
/// `phase_timings_ms`, where it would be summed as time spent: on the busiest
/// repository `landed_proof_session_budget_doubled` summed to 1,617,540 s
/// over 21 worker runs. The occurrence is counted (`phase_counts`, with a
/// zero timing) and the value goes to the `phase_values_ms` attachment, the
/// largest seen per name.
pub(crate) fn value(name: &'static str, configured: Duration) {
    add(name, Duration::ZERO);
    ACTIVE.with(|active| {
        if let Some(recorder) = active.borrow().as_ref()
            && let Ok(mut accumulated) = recorder.0.lock()
        {
            let millis = u64::try_from(configured.as_millis()).unwrap_or(u64::MAX);
            let values = accumulated
                .attachments
                .entry("phase_values_ms")
                .or_insert_with(|| serde_json::Value::Object(Default::default()));
            if let serde_json::Value::Object(fields) = values {
                let largest = fields
                    .get(name)
                    .and_then(serde_json::Value::as_u64)
                    .map_or(millis, |seen| seen.max(millis));
                fields.insert(name.to_string(), largest.into());
            }
        }
    });
}

/// Accumulate one occurrence of `elapsed` under `key` in the attachment
/// `name`: `{key: {"count", "total_ms", "max_ms"}}`. For a breakdown whose
/// keys are not known in advance (which claim held a lock, say). `key` must
/// name an operation, never a path or an id. Free when no command is
/// recording.
pub(crate) fn add_keyed(name: &'static str, key: &str, elapsed: Duration) {
    ACTIVE.with(|active| {
        if let Some(recorder) = active.borrow().as_ref()
            && let Ok(mut accumulated) = recorder.0.lock()
        {
            accumulated.add_keyed(name, key, elapsed);
        }
    });
}

/// Attach one structured field, `name`, to the command's metric line. For
/// facts that are not durations, such as a lock's queue position or who held
/// it. An object merges into an object already attached under that name (its
/// keys win); anything else replaces it. Free when no command is recording.
pub(crate) fn attach(name: &'static str, value: serde_json::Value) {
    ACTIVE.with(|active| {
        if let Some(recorder) = active.borrow().as_ref()
            && let Ok(mut accumulated) = recorder.0.lock()
        {
            if let serde_json::Value::Object(fields) = &value
                && let Some(serde_json::Value::Object(existing)) =
                    accumulated.attachments.get_mut(name)
            {
                existing.extend(fields.clone());
            } else {
                accumulated.attachments.insert(name, value);
            }
        }
    });
}

/// Append `entry` to the array attached under `name`, keeping at most `max`
/// entries (later ones are dropped): a bounded sample of a recurring event
/// for one recorded run. Free when no command is recording.
pub(crate) fn attach_bounded_sample(name: &'static str, entry: serde_json::Value, max: usize) {
    ACTIVE.with(|active| {
        if let Some(recorder) = active.borrow().as_ref()
            && let Ok(mut accumulated) = recorder.0.lock()
        {
            match accumulated.attachments.get_mut(name) {
                Some(serde_json::Value::Array(entries)) => {
                    if entries.len() < max {
                        entries.push(entry);
                    }
                }
                _ => {
                    if max > 0 {
                        accumulated
                            .attachments
                            .insert(name, serde_json::Value::Array(vec![entry]));
                    }
                }
            }
        }
    });
}

/// Count `id` under `name` once, however often it is seen while recording.
/// The metric line carries only how many distinct ids were seen
/// (`phase_distinct_counts`), never the ids.
pub(crate) fn add_distinct(name: &'static str, id: i64) {
    ACTIVE.with(|active| {
        if let Some(recorder) = active.borrow().as_ref()
            && let Ok(mut accumulated) = recorder.0.lock()
        {
            accumulated.distinct.entry(name).or_default().insert(id);
        }
    });
}

/// The span name for a child process: Git is by far the most frequent child
/// and the one whose cost depends on the repository, so it is told apart.
pub(crate) fn subprocess_span(command: &std::process::Command) -> Span {
    let program = command.get_program().to_string_lossy();
    let git = std::path::Path::new(command.get_program())
        .file_stem()
        .is_some_and(|stem| stem == "git");
    let mut span = span(if git {
        "subprocess_git"
    } else {
        "subprocess_other"
    });
    let args = git.then(|| {
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    });
    let git_subcommand = args.as_ref().map(|args| {
        let words = args.iter().map(String::as_str).collect::<Vec<_>>();
        crate::git::git_subcommand_key(&words)
    });
    span.git_subcommand = git_subcommand;
    if span.thread_id.is_some() {
        let args = args.unwrap_or_else(|| {
            command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect()
        });
        span.bucket =
            crate::latency_attribution::child_process_bucket(&program, git_subcommand, &args);
    }
    if span.thread_id.is_some()
        && let Some((recorder, id)) = &span.open
        && let Ok(mut accumulated) = recorder.0.lock()
        && let Some(open) = accumulated.open.get_mut(id)
    {
        open.bucket = span.bucket;
    }
    span
}

impl Recorder {
    /// A copy of what accumulated, with every still-open span closed at
    /// `now`, and those open spans from outermost (opened first) to innermost.
    /// For a command interrupted mid-span: its row then carries the time
    /// spent in the span it never left. Waits at most `wait` for the lock,
    /// polling, because the interrupted thread may hold it; `None` when it
    /// stays busy. A poisoned lock still yields its data.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn snapshot_closing_open_spans(
        &self,
        now: Instant,
        wait: Duration,
    ) -> Option<(Recorder, Vec<OpenSpan>)> {
        let deadline = Instant::now() + wait;
        let mut copy = loop {
            match self.0.try_lock() {
                Ok(accumulated) => break accumulated.clone(),
                Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                    break poisoned.into_inner().clone();
                }
                Err(std::sync::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(std::sync::TryLockError::WouldBlock) => return None,
            }
        };
        let mut open: Vec<(u64, OpenSpanState)> =
            std::mem::take(&mut copy.open).into_iter().collect();
        open.sort_by_key(|(id, span)| (span.started, *id));
        let open = open
            .into_iter()
            .map(|(id, span)| {
                copy.add(span.name, span.started, now);
                if copy.latency_enabled {
                    copy.latency_censored_spans = copy.latency_censored_spans.saturating_add(1);
                    if let Some(thread_id) = span.thread_id {
                        copy.add_latency_interval(RecordedInterval {
                            name: span.name,
                            started: span.started,
                            ended: now,
                            thread_id,
                            span_id: id,
                            parent_span_id: span.parent_span_id,
                            bucket: span.bucket,
                        });
                    }
                }
                OpenSpan {
                    name: span.name,
                    elapsed: now.saturating_duration_since(span.started),
                }
            })
            .collect();
        Some((Recorder(Arc::new(Mutex::new(copy)), self.1), open))
    }

    /// The spans open right now, outermost first, without closing them.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn open_spans(&self, now: Instant) -> Vec<OpenSpan> {
        let Ok(accumulated) = self.0.try_lock() else {
            return Vec::new();
        };
        let mut open: Vec<_> = accumulated
            .open
            .iter()
            .map(|(id, state)| (*id, *state))
            .collect();
        open.sort_by_key(|(id, state)| (state.started, *id));
        open.into_iter()
            .map(|(_, state)| OpenSpan {
                name: state.name,
                elapsed: now.saturating_duration_since(state.started),
            })
            .collect()
    }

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

    /// Milliseconds and occurrence counts per span, by name.
    pub(crate) fn totals(&self) -> (BTreeMap<String, u64>, BTreeMap<String, u64>) {
        let Ok(accumulated) = self.0.lock() else {
            return Default::default();
        };
        let totals = &accumulated.totals;
        let millis = totals
            .iter()
            .map(|(name, total)| (name.to_string(), total.micros / 1000))
            .collect();
        let counts = totals
            .iter()
            .map(|(name, total)| (name.to_string(), total.count))
            .collect();
        (millis, counts)
    }

    /// Microseconds per span, by name; for harnesses that need finer than
    /// [`Recorder::totals`]'s milliseconds.
    #[cfg(test)]
    pub(crate) fn totals_micros(&self) -> BTreeMap<String, u64> {
        let Ok(accumulated) = self.0.lock() else {
            return Default::default();
        };
        accumulated
            .totals
            .iter()
            .map(|(name, total)| (name.to_string(), total.micros))
            .collect()
    }

    /// The structured fields attached with [`attach`], by name.
    pub(crate) fn attachments(&self) -> BTreeMap<String, serde_json::Value> {
        let Ok(accumulated) = self.0.lock() else {
            return BTreeMap::new();
        };
        let mut attachments: BTreeMap<String, serde_json::Value> = accumulated
            .attachments
            .iter()
            .map(|(name, value)| (name.to_string(), value.clone()))
            .collect();
        if !accumulated.distinct.is_empty() {
            let counts: BTreeMap<&str, usize> = accumulated
                .distinct
                .iter()
                .map(|(name, ids)| (*name, ids.len()))
                .collect();
            attachments.insert("phase_distinct_counts".into(), serde_json::json!(counts));
        }
        attachments
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latency_attribution_is_opt_in_and_counts_censored_spans() {
        let disabled = Recorder::with_latency_attribution(false);
        let started = Instant::now();
        {
            let _installed = install(disabled.clone());
            drop(span("lifecycle_lock_wait"));
        }
        assert!(
            disabled
                .attribution(started, Instant::now())
                .get("latency_attribution")
                .is_none()
        );

        let enabled = Recorder::with_latency_attribution(true);
        let _installed = install(enabled.clone());
        let started = Instant::now();
        let open = span("lifecycle_lock_wait");
        let now = Instant::now();
        let (snapshot, open_spans) = enabled
            .snapshot_closing_open_spans(now, Duration::ZERO)
            .expect("the recorder lock is free");
        assert_eq!(open_spans.len(), 1);
        let attributed = snapshot.attribution(started, now);
        let latency = &attributed["latency_attribution"];
        assert_eq!(latency["schema_version"], 1);
        assert_eq!(latency["span_count"], 1);
        assert_eq!(latency["censored_spans"], 1);
        assert_eq!(latency["pressure_evidence"]["host_memory"], "unknown");
        assert_eq!(
            latency["exclusive_wall_ms"]["lock_wait"]
                .as_u64()
                .unwrap_or(0)
                + latency["exclusive_wall_ms"]["unknown"]
                    .as_u64()
                    .unwrap_or(0),
            latency["elapsed_ms"]
        );
        drop(open);
    }

    #[test]
    fn spans_accumulate_across_threads_and_only_while_installed() {
        add("ignored", Duration::from_millis(5));
        let recorder = Recorder::default();
        {
            let _installed = install(recorder.clone());
            add("work", Duration::from_millis(3));
            drop(span("scoped"));
            let handed_on = active().unwrap();
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    let _installed = install(handed_on);
                    add("work", Duration::from_millis(4));
                });
            });
        }
        add("ignored", Duration::from_millis(5));
        let (millis, counts) = recorder.totals();
        assert_eq!(millis.get("work"), Some(&7));
        assert_eq!(counts.get("work"), Some(&2));
        assert_eq!(counts.get("scoped"), Some(&1));
        assert!(!counts.contains_key("ignored"));
    }

    #[test]
    fn attribution_partitions_parallel_children_and_nested_queue_time() {
        let recorder = Recorder::default();
        let _installed = install(recorder.clone());
        let start = Instant::now();
        let ms = |value| start + Duration::from_millis(value);
        record("subprocess_git", ms(1), ms(8));
        record("subprocess_other", ms(3), ms(9));
        record("process_spawn_lock_wait", ms(2), ms(4));
        record("repository_write_lock_wait", ms(8), ms(12));
        record("gate_verdict_wait", ms(0), ms(1));
        add("push_remote_tip_redecided", Duration::ZERO);
        let costs = recorder.attribution(start, ms(10));
        assert_eq!(costs["child_command_ms"], 5);
        assert_eq!(costs["queue_wait_ms"], 5);
        assert_eq!(costs["broker_and_unattributed_ms"], 0);
        assert_eq!(costs["retries"], 1);
    }

    #[test]
    fn distinct_counts_count_each_id_once_and_attach_no_id() {
        let recorder = Recorder::default();
        {
            let _installed = install(recorder.clone());
            for id in [4_711, 4_712, 4_711] {
                add_distinct("judged", id);
            }
        }
        add_distinct("judged", 4_713);
        assert_eq!(
            recorder.attachments()["phase_distinct_counts"],
            serde_json::json!({ "judged": 2 })
        );
        assert!(
            Recorder::default().attachments().is_empty(),
            "absent when nothing was counted"
        );
    }

    #[test]
    fn attachments_merge_by_name_and_only_while_installed() {
        attach("ignored", serde_json::json!(1));
        let recorder = Recorder::default();
        {
            let _installed = install(recorder.clone());
            attach(
                "lock",
                serde_json::json!({"queue_position": 3, "wait_ms": 7}),
            );
            attach(
                "lock",
                serde_json::json!({"queue_position": 0, "held_ms": 2}),
            );
            attach("scalar", serde_json::json!(1));
            attach("scalar", serde_json::json!(2));
        }
        let attachments = recorder.attachments();
        assert_eq!(
            attachments.get("lock"),
            Some(&serde_json::json!({"queue_position": 0, "wait_ms": 7, "held_ms": 2}))
        );
        assert_eq!(attachments.get("scalar"), Some(&serde_json::json!(2)));
        assert!(!attachments.contains_key("ignored"));
    }

    #[test]
    fn configured_values_are_counted_not_timed() {
        let recorder = Recorder::default();
        {
            let _installed = install(recorder.clone());
            value("budget", Duration::from_secs(3_600));
            value("budget", Duration::from_secs(60));
        }
        let (millis, counts) = recorder.totals();
        assert_eq!(millis.get("budget"), Some(&0));
        assert_eq!(counts.get("budget"), Some(&2));
        assert_eq!(
            recorder.attachments().get("phase_values_ms"),
            Some(&serde_json::json!({"budget": 3_600_000}))
        );
    }

    #[test]
    fn keyed_occurrences_accumulate_count_total_and_max() {
        let recorder = Recorder::default();
        {
            let _installed = install(recorder.clone());
            add_keyed("holders", "retire strip.rs:10", Duration::from_secs(6));
            add_keyed("holders", "retire strip.rs:10", Duration::from_secs(9));
            add_keyed("holders", "gc gc.rs:20", Duration::from_secs(5));
        }
        assert_eq!(
            recorder.attachments().get("holders"),
            Some(&serde_json::json!({
                "retire strip.rs:10": {"count": 2, "total_ms": 15_000, "max_ms": 9_000},
                "gc gc.rs:20": {"count": 1, "total_ms": 5_000, "max_ms": 5_000},
            }))
        );
    }

    #[test]
    fn interrupted_snapshots_close_open_spans_without_touching_the_recorder() {
        let recorder = Recorder::default();
        let _installed = install(recorder.clone());
        add("finished", Duration::from_millis(2));
        let outer = span("outer");
        std::thread::sleep(Duration::from_millis(3));
        let inner = span("subprocess_git");
        std::thread::sleep(Duration::from_millis(3));
        let started = outer.started;
        let now = Instant::now();
        let (snapshot, open) = recorder
            .snapshot_closing_open_spans(now, Duration::from_millis(100))
            .expect("the lock is free");
        let names: Vec<_> = open.iter().map(|span| span.name).collect();
        assert_eq!(names, ["outer", "subprocess_git"], "outermost first");
        assert!(open[0].elapsed >= open[1].elapsed);
        assert!(open[1].elapsed >= Duration::from_millis(3));
        let (millis, counts) = snapshot.totals();
        assert!(millis["outer"] >= 6, "{millis:?}");
        assert_eq!(counts["finished"], 1);
        assert_eq!(counts["subprocess_git"], 1);
        assert!(snapshot.attribution(started, now)["child_command_ms"].as_u64() >= Some(3));
        assert_eq!(
            recorder.open_spans(now).len(),
            2,
            "still open in the original"
        );
        assert!(
            !recorder.totals().1.contains_key("outer"),
            "not closed in the original"
        );
        drop(inner);
        drop(outer);
        assert!(recorder.open_spans(Instant::now()).is_empty());
        assert_eq!(recorder.totals().1["outer"], 1);
    }

    #[test]
    fn spans_opened_without_a_recorder_are_not_tracked() {
        let outer = span("unrecorded");
        let recorder = Recorder::default();
        let _installed = install(recorder.clone());
        drop(outer);
        assert!(recorder.open_spans(Instant::now()).is_empty());
    }

    #[test]
    fn git_children_are_told_apart_from_other_children() {
        let recorder = Recorder::default();
        let _installed = install(recorder.clone());
        drop(subprocess_span(&std::process::Command::new(
            "/opt/homebrew/bin/git",
        )));
        drop(subprocess_span(&std::process::Command::new("gh")));
        let (_, counts) = recorder.totals();
        assert_eq!(counts.get("subprocess_git"), Some(&1));
        assert_eq!(counts.get("subprocess_other"), Some(&1));
    }

    #[test]
    fn git_children_are_broken_down_by_subcommand() {
        let recorder = Recorder::default();
        let _installed = install(recorder.clone());
        for args in [
            vec!["-C", "/some/path", "status", "--porcelain"],
            vec!["status"],
            vec!["stash", "list"],
            vec![
                "-c",
                "name=secret",
                "switch",
                "-c",
                "secret-branch",
                "secret-rev",
            ],
            vec!["frobnicate", "/secret/path"],
        ] {
            let mut command = std::process::Command::new("git");
            command.args(args);
            drop(subprocess_span(&command));
        }
        let by = recorder.0.lock().unwrap().attachments["git_child_by_subcommand"].clone();
        assert_eq!(by["status"]["count"], 2);
        assert_eq!(by["stash_list"]["count"], 1);
        assert_eq!(by["switch"]["count"], 1);
        assert_eq!(by["other"]["count"], 1);
        assert!(!by.to_string().contains("secret"));
    }
}
