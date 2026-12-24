//! Humanized durations and the clock.

use super::*;

/// Milliseconds as the shortest readable span: `850ms`, `4.2s`, `1m 31s`.
pub(crate) fn humanize_ms(milliseconds: u64) -> String {
    match milliseconds {
        0..=999 => format!("{milliseconds}ms"),
        1_000..=59_999 => format!("{:.1}s", milliseconds as f64 / 1_000.0),
        _ => humanize_duration(milliseconds / 1_000),
    }
}

pub(crate) fn humanize_duration(seconds: u64) -> String {
    match seconds {
        0..=59 => format!("{seconds}s"),
        _ => format!("{}m {}s", seconds / 60, seconds % 60),
    }
}

pub(super) fn unix_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}
