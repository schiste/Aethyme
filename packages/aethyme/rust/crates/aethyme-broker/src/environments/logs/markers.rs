//! Run markers written into logs.

/// The prefix of an Aethyme marker line written at `now_ms`.
pub fn marker_prefix(now_ms: i64) -> String {
    format!(
        "[aethyme {}]",
        crate::cli::insights::timestamp_millis(now_ms)
    )
}

/// Timestamp every `[aethyme] ` marker line in `text` (#1522). Output lines
/// a hook printed are left as they are.
pub fn stamp_markers(text: &str, now_ms: i64) -> String {
    if !text.contains("[aethyme] ") {
        return text.to_string();
    }
    let prefix = format!("{} ", marker_prefix(now_ms));
    text.split_inclusive('\n')
        .map(|line| match line.strip_prefix("[aethyme] ") {
            Some(rest) => format!("{prefix}{rest}"),
            None => line.to_string(),
        })
        .collect()
}

/// Whether `line` is the marker that starts a run: `[aethyme <time>] <label>:
/// started` before a hook, `... <component>: start` before a process.
pub(super) fn starts_run(line: &str) -> bool {
    line.starts_with("[aethyme ") && (line.ends_with(": started") || line.ends_with(": start"))
}
