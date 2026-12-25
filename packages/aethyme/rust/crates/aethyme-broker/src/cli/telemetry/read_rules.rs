//! Slow reads, outcome-only commands and the row itself.

use super::*;

/// From this long, an `operations` read view writes its timing line.
pub(super) const SLOW_READ_METRIC_FLOOR: std::time::Duration = std::time::Duration::from_secs(1);

/// A slow `operations` read records its row although a fast one stays quiet.
///
/// `operations list --session N --provider git` read 1 GB of history per call
/// on the busiest repository and left no trace, so its cost was found only by
/// sampling live processes. The row is a log append: no broker state, no
/// outcome event. `--read-only-snapshot` still writes nothing at all.
pub(super) fn slow_read_records_metric(args: &[String], elapsed: std::time::Duration) -> bool {
    elapsed >= SLOW_READ_METRIC_FLOOR
        && args.first().map(String::as_str) == Some("operations")
        && !args.iter().any(|arg| arg == "--read-only-snapshot")
}

/// `gates affected` opts into a timing line while preserving its read-only
/// event-store contract. Other outcome events follow the command metric policy.
pub(super) fn command_records_outcome(args: &[String]) -> bool {
    !matches!(
        (
            args.first().map(String::as_str),
            args.get(1).map(String::as_str)
        ),
        (Some("gates"), Some("affected"))
            | (
                Some("gc"),
                Some("__continue-artifacts" | "__check-due" | "__trash-catchup" | "__retire-lane")
            )
    ) && command_records_metric(args)
}

/// One `command-metrics.jsonl` row.
///
/// `aethyme_version` is what makes two releases comparable: impact is measured
/// by deploying a release and reading the rows it wrote, and a row that does
/// not say which binary produced it can only be attributed by guessing from
/// its timestamp. `extra_fields` is either empty or begins with a comma.
pub(super) fn metric_line(
    ts: i64,
    label: &str,
    duration_ms: i64,
    exit: u8,
    output_bytes: u64,
    extra_fields: &str,
) -> String {
    format!(
        "{{\"ts\":{ts},\"aethyme_version\":\"{}\",\"command\":\"{label}\",\"duration_ms\":{duration_ms},\"exit\":{exit},\"output_bytes\":{output_bytes}{extra_fields}}}\n",
        env!("CARGO_PKG_VERSION")
    )
}
