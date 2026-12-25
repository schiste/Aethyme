//! The verdict on one metric row.

use super::*;

/// The `ts` of a row that starts `{"ts":<integer>,` (or `}`), the shape the
/// broker writes, without parsing the rest; `None` for any other start
/// (`-0` included, which `Value` reads as a float).
pub(in super::super) fn leading_metric_row_timestamp(line: &[u8]) -> Option<i64> {
    let rest = line.strip_prefix(b"{\"ts\":")?;
    let (negative, digits) = match rest.strip_prefix(b"-") {
        Some(digits) => (true, digits),
        None => (false, rest),
    };
    let length = digits
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if length == 0 || (length > 1 && digits[0] == b'0') {
        return None;
    }
    if !matches!(digits.get(length), Some(b',' | b'}')) {
        return None;
    }
    let mut value = 0_i64;
    for digit in &digits[..length] {
        value = value
            .checked_mul(10)?
            .checked_add(i64::from(digit - b'0'))?;
    }
    if negative && value == 0 {
        return None;
    }
    Some(if negative { -value } else { value })
}

/// One row's trim verdict: whether it is removed, and the `ts` it carries
/// for the newest-row clock check. Every trim (reviewed or unattended)
/// classifies rows with this rule.
///
/// A row is removed only when [`validated_metric_row_timestamp`] (which
/// agrees with a full `serde_json::Value` parse on every input) reads a `ts`
/// older than `cutoff`, so no line the full parse would keep is removed: a
/// malformed or timestamp-free line is always kept.
///
/// Measured on 2026-11-26, parsing every row into a JSON tree staged a
/// 508 MB log at 3.5 MB/s inside a background worker, so the unattended trim
/// never finished in its budget. Two shortcuts follow. A row in the broker's
/// own shape whose leading `ts` is inside retention is kept without being
/// read further; every other row takes the validating walk, which builds
/// nothing. The kept-early rows differ from the full parse in two reported
/// values, never in what is kept: such a row damaged after its leading `ts`
/// is no longer counted as malformed (so `gc plan` no longer raises a
/// `command_metric_line` blocker for it), and its leading `ts` (not a later
/// duplicate) feeds the newest-row clock check, where the full parse would
/// have read a later duplicate or, for a damaged row, nothing.
pub(in super::super) fn metric_row_verdict(line: &[u8], cutoff: i64) -> (bool, Option<i64>) {
    match leading_metric_row_timestamp(line) {
        Some(timestamp) if timestamp >= cutoff => (false, Some(timestamp)),
        _ => {
            let timestamp = validated_metric_row_timestamp(line);
            (
                timestamp.is_some_and(|timestamp| timestamp < cutoff),
                timestamp,
            )
        }
    }
}
