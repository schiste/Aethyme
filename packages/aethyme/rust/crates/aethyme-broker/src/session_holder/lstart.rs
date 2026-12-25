//! Reading a `ps` start text.

use super::*;

/// Epoch milliseconds of a C-locale `ps -o lstart` start text
/// (`Mon Oct 5 21:56:54 2026`), read as local time the way `ps` printed it.
/// `None` for anything else, a localized text included: a start the broker
/// cannot read exactly is never compared with a clock.
pub(crate) fn lstart_epoch_ms(started: &str) -> Option<i64> {
    let fields: Vec<&str> = started.split_whitespace().collect();
    let [weekday, month, day, time, year] = fields.as_slice() else {
        return None;
    };
    let weekday = LSTART_WEEKDAYS.iter().position(|name| name == weekday)?;
    let month = LSTART_MONTHS.iter().position(|name| name == month)?;
    let day = day
        .parse::<i32>()
        .ok()
        .filter(|day| (1..=31).contains(day))?;
    let year = year
        .parse::<i32>()
        .ok()
        .filter(|year| (1970..=9999).contains(year))?;
    let mut clock = time.split(':').map(|part| part.parse::<i32>().ok());
    let (Some(Some(hour)), Some(Some(minute)), Some(Some(second)), None) =
        (clock.next(), clock.next(), clock.next(), clock.next())
    else {
        return None;
    };
    if !(0..24).contains(&hour) || !(0..60).contains(&minute) || !(0..=60).contains(&second) {
        return None;
    }
    local_epoch_seconds(year, month, day, hour, minute, second, weekday)?.checked_mul(1_000)
}

/// The epoch seconds of a local calendar time, or `None` when it does not
/// name a real day (a normalized date, or the weekday disagrees).
#[cfg(unix)]
// `time_t` is already `i64` on some targets only.
#[allow(clippy::useless_conversion)]
fn local_epoch_seconds(
    year: i32,
    month: usize,
    day: i32,
    hour: i32,
    minute: i32,
    second: i32,
    weekday: usize,
) -> Option<i64> {
    // SAFETY: `libc::tm` is plain old data; an all-zero value (including a
    // null `tm_zone` on platforms that have it) is a valid input to `mktime`.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = year - 1900;
    tm.tm_mon = month as libc::c_int;
    tm.tm_mday = day;
    tm.tm_hour = hour;
    tm.tm_min = minute;
    tm.tm_sec = second;
    tm.tm_isdst = -1;
    // SAFETY: `tm` is a live, writable, initialized `libc::tm`; `mktime`
    // reads and normalizes it in place.
    let seconds = unsafe { libc::mktime(&mut tm) };
    if seconds == -1 {
        return None;
    }
    (tm.tm_mday == day && tm.tm_mon == month as libc::c_int && tm.tm_wday == weekday as libc::c_int)
        .then_some(i64::from(seconds))
}

#[cfg(not(unix))]
fn local_epoch_seconds(
    _year: i32,
    _month: usize,
    _day: i32,
    _hour: i32,
    _minute: i32,
    _second: i32,
    _weekday: usize,
) -> Option<i64> {
    None
}
