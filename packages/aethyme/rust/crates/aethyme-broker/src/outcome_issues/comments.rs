//! Repeat and resolve comments, and the UTC day.

use super::*;

pub(super) fn repeat_comment(body: &str) -> String {
    format!("Still failing.\n\n{}", clean(body, COMMENT_MAX_BYTES))
}

pub(super) fn resolve_comment(body: Option<&str>) -> String {
    match body {
        Some(body) if !body.trim().is_empty() => {
            format!("Recovered; closing.\n\n{}", clean(body, COMMENT_MAX_BYTES))
        }
        _ => "Recovered; closing.".to_string(),
    }
}

/// `YYYY-MM-DD` (UTC) of a millisecond timestamp.
pub(super) fn utc_day(now_ms: i64) -> String {
    let days = now_ms.div_euclid(86_400_000);
    // Civil-from-days (Howard Hinnant), proleptic Gregorian.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}
