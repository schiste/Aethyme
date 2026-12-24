//! Reading ISO 8601 UTC timestamps.

use super::*;

/// `2026-09-30T20:28:04Z` (or with fractional seconds) to Unix milliseconds.
pub(crate) fn parse_iso8601_utc_ms(raw: &str) -> Option<i64> {
    let (date, time) = raw.split_once('T')?;
    if !time.ends_with('Z') {
        // A non-UTC offset would need real offset arithmetic; these fields are
        // documented as UTC and an offset means something upstream changed.
        return None;
    }
    let time = time.trim_end_matches('Z');
    let time = time.split_once('.').map_or(time, |(whole, _)| whole);

    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: u32 = date_parts.next()?.parse().ok()?;
    let day: u32 = date_parts.next()?.parse().ok()?;
    if date_parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    let mut time_parts = time.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let second: i64 = time_parts.next()?.parse().ok()?;
    if time_parts.next().is_some() || hour > 23 || minute > 59 || second > 60 {
        return None;
    }

    let days = days_from_civil(year, month, day);
    Some((days * 86_400 + hour * 3_600 + minute * 60 + second.min(59)) * 1_000)
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
///
/// The inverse of [`crate::cli::insights`]'s `civil_from_days`, kept here so
/// the provider timestamp parsing does not depend on a CLI module. March is
/// treated as month 0 so the leap day lands at the end of the year and no
/// separate correction is needed.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let month = i64::from(month);
    let day = i64::from(day);
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_of_year = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_of_year + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}
