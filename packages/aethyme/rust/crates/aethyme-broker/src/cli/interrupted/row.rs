//! The interrupted command's metrics row.

use super::*;

#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn lock_within<T>(
    mutex: &Mutex<T>,
    deadline: Instant,
) -> Option<std::sync::MutexGuard<'_, T>> {
    loop {
        match mutex.try_lock() {
            Ok(guard) => return Some(guard),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(std::sync::TryLockError::WouldBlock) => return None,
        }
    }
}

#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn open_spans_json(open: &[crate::phase_telemetry::OpenSpan]) -> serde_json::Value {
    serde_json::Value::Array(open.iter().map(|span| span.name.into()).collect())
}

/// Elapsed milliseconds per open span name; a name open more than once (two
/// worker threads in the same step) reports the longest.
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn open_elapsed_json(open: &[crate::phase_telemetry::OpenSpan]) -> serde_json::Value {
    let mut elapsed = serde_json::Map::new();
    for span in open {
        let millis = span.elapsed.as_millis() as u64;
        let longest = elapsed
            .get(span.name)
            .and_then(serde_json::Value::as_u64)
            .map_or(millis, |seen| seen.max(millis));
        elapsed.insert(span.name.to_string(), longest.into());
    }
    serde_json::Value::Object(elapsed)
}

/// Write the interrupted command's row. Every wait is bounded by `deadline`.
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn write_interrupted_row(signal: i32, deadline: Instant) {
    if let Some(delay) = std::env::var(TEST_FLUSH_DELAY_ENV)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
    {
        std::thread::sleep(
            Duration::from_millis(delay).min(deadline.saturating_duration_since(Instant::now())),
        );
    }
    let ended = Instant::now();
    let Some((args, started, recorder, output_before)) = ({
        let running = lock_within(&RUNNING, deadline);
        running.and_then(|running| {
            running.as_ref().map(|running| {
                (
                    running.args.clone(),
                    running.started,
                    running.recorder.clone(),
                    running.output_before,
                )
            })
        })
    }) else {
        return;
    };
    let Some(label) = super::super::telemetry::safe_command_surface(&args) else {
        return;
    };
    let remaining = deadline.saturating_duration_since(Instant::now());
    let (spans, open) = recorder
        .snapshot_closing_open_spans(ended, remaining / 4)
        .unwrap_or_default();
    let mut details = super::super::telemetry::with_spans(serde_json::Map::new(), &spans);
    if let Some(cpu) = super::super::telemetry::process_cpu_ms() {
        details.insert("cpu_ms".into(), cpu);
    }
    details.insert(
        "interrupted".into(),
        serde_json::json!({
            "signal": signal_name(signal),
            "in_span": open.last().map(|span| span.name),
            "open_spans": open_spans_json(&open),
            "open_span_elapsed_ms": open_elapsed_json(&open),
        }),
    );
    let session = match SESSION.load(Ordering::Relaxed) {
        NO_SESSION => session_flag(&args),
        id => Some(id),
    };
    if args.first().is_some_and(|command| command == "hook") && session.is_none() {
        return;
    }
    let Some(main_root) = main_root_for(deadline) else {
        return;
    };
    let line = super::super::telemetry::command_metric_line(
        &label,
        (ended - started).as_millis() as i64,
        u8::try_from(128 + signal).unwrap_or(u8::MAX),
        crate::cli_output::process_emitted_bytes().saturating_sub(output_before),
        session,
        spans.attribution(started, ended),
        details,
    );
    let Some(path) = super::super::telemetry::command_metrics_path(&main_root) else {
        return;
    };
    let wait = APPEND_LOCK_BUDGET.min(deadline.saturating_duration_since(Instant::now()));
    crate::gc::metrics_trim::append_command_metric_line_within(
        &main_root,
        &path,
        line.as_bytes(),
        wait,
    );
}
