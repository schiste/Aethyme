//! Durations as text.

use super::*;

/// A duration, with the distribution's shape rather than just its mean.
pub(super) fn duration(summary: &DurationSummary) -> String {
    if summary.count == 0 {
        return "unmeasured".to_string();
    }
    let mut text = format!(
        "p50 {}  mean {}  p95 {}",
        optional_duration(summary.p50_ms),
        duration_ms(summary.mean_ms.unwrap_or(0)),
        optional_duration(summary.p95_ms),
    );
    if (summary.count as usize) < insights::DISTRIBUTION_FLOOR {
        text.push_str(&format!(
            "  ({} samples, too few for a percentile)",
            summary.count
        ));
    }
    text
}

pub(super) fn duration_ms(ms: i64) -> String {
    if ms == 0 {
        return "0s".to_string();
    }
    let seconds = ms / 1_000;
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return format!("{minutes}m{:02}s", seconds % 60);
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("{hours}h{:02}m", minutes % 60);
    }
    format!("{}d{:02}h", hours / 24, hours % 24)
}

pub(super) fn minutes(ms: i64) -> String {
    if ms % 60_000 == 0 {
        format!("{}m", ms / 60_000)
    } else {
        duration_ms(ms)
    }
}

/// A single duration, or an explicit absence. Never `0`, because a missing
/// measurement and an instantaneous one are different facts.
pub(super) fn optional_duration(ms: Option<i64>) -> String {
    ms.map_or("unknown".to_string(), duration_ms)
}
