//! The report timestamps.

use std::time::{SystemTime, UNIX_EPOCH};

/// Current UTC instant in the two renderings the report needs:
/// `datetime.now(UTC).isoformat()` (`YYYY-MM-DDTHH:MM:SS.ffffff+00:00`)
/// and `strftime('%Y-%m-%d %H:%M:%S UTC')`.
pub fn now_timestamps() -> (String, String) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    render(now.as_secs() as i64, now.subsec_micros())
}

/// The two renderings of the instant `secs` and `micros` after the epoch.
pub(super) fn render(secs: i64, micros: u32) -> (String, String) {
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;
    // Python isoformat omits `.ffffff` when microsecond == 0; matched
    // here for exactness (a once-in-a-million cosmetic case).
    let iso = if micros == 0 {
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}+00:00")
    } else {
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{micros:06}+00:00")
    };
    let display = format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC");
    (iso, display)
}

/// Days-since-epoch → (year, month, day). Howard Hinnant's
/// civil_from_days (same algorithm as `aethyme_enhance::timeutil`).
pub(super) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}
