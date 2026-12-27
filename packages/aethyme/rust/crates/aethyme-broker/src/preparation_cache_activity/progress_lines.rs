//! The lines that tell who holds the cache and how far it is.

use super::*;

pub(super) fn progress_line(
    record: &PreparationCacheActivity,
    operation_elapsed: Duration,
    lease_elapsed: Option<Duration>,
) -> String {
    let lease = lease_elapsed.map_or_else(
        || "the cache lease is not held yet".to_owned(),
        |elapsed| {
            format!(
                "lease held {}s, other prepares of this repository wait",
                elapsed.as_secs()
            )
        },
    );
    let mut line = format!(
        "preparation cache: {}{} for {}s: {}; {lease}",
        record.operation.describe(),
        record
            .detail
            .as_deref()
            .map_or_else(String::new, |detail| format!(" {detail:?}")),
        operation_elapsed.as_secs(),
        progress_text(record),
    );
    let hint = record.operation.hint();
    if !hint.is_empty() {
        line.push_str("; ");
        line.push_str(hint);
    }
    line
}

fn progress_text(record: &PreparationCacheActivity) -> String {
    let mut text = match record.items_total {
        Some(total) if record.items_total_is_lower_bound => format!(
            "{} of at least {total} {}",
            record.items_done,
            record.operation.items()
        ),
        Some(total) => format!(
            "{} of {total} {}",
            record.items_done,
            record.operation.items()
        ),
        None => format!("{} {}", record.items_done, record.operation.items()),
    };
    if let Some(bytes) = record.bytes_observed {
        text.push_str(&format!(", {bytes} bytes"));
    }
    text
}

/// One line naming what a holder is doing, for a waiting prepare.
pub(crate) fn describe_holder(record: &PreparationCacheActivity, now_ms: i64) -> String {
    let elapsed = |since: i64| now_ms.saturating_sub(since).max(0) / 1000;
    let held = record.lease_acquired_at_ms.map_or_else(
        || "is not holding the cache yet".to_owned(),
        |acquired| format!("has held the cache {}s", elapsed(acquired)),
    );
    format!(
        "the holder, session {} (pid {}), is {}{} for {}s ({}) and {held}",
        record.session_id,
        record.holder_pid,
        record.operation.describe(),
        record
            .detail
            .as_deref()
            .map_or_else(String::new, |detail| format!(" {detail:?}")),
        elapsed(record.operation_started_at_ms),
        progress_text(record),
    )
}
