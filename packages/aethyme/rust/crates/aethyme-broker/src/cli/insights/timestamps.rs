//! Instants as ISO-8601 and RFC 3339 text.

use super::*;

pub(super) fn optional_timestamp(ms: Option<i64>) -> String {
    ms.map_or("unknown".to_string(), timestamp)
}

/// Unix milliseconds as an ISO-8601 UTC instant.
///
/// Civil-from-days rather than a date library: the broker already depends on
/// exactly one calendar conversion elsewhere and a report nobody parses is not
/// a reason to add a dependency. Valid for every instant this can see, since
/// they come from `now_ms()`.
pub(super) fn timestamp(ms: i64) -> String {
    let seconds = ms.div_euclid(1_000);
    let days = seconds.div_euclid(86_400);
    let time_of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        time_of_day / 3_600,
        (time_of_day % 3_600) / 60,
        time_of_day % 60
    )
}

/// Unix milliseconds as an RFC 3339 UTC instant with milliseconds, for log
/// lines that must line up with millisecond history timestamps (#1521).
pub(crate) fn timestamp_millis(ms: i64) -> String {
    let base = timestamp(ms);
    format!(
        "{}.{:03}Z",
        base.trim_end_matches('Z'),
        ms.rem_euclid(1_000)
    )
}

/// Days since 1970-01-01 to a proleptic Gregorian date.
///
/// Howard Hinnant's `civil_from_days`: the era is a 400-year cycle, the year
/// within it shifts by the accumulated leap days, and the day of the year is
/// converted with a March-based formula that avoids a separate leap adjustment.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}
