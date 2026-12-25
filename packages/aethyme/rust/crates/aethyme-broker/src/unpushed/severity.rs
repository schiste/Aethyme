//! How loudly to report unpushed work.

use super::*;

/// How loudly to report a session's unpushed commits.
///
/// Without the push lane nobody has promised to push, so the count is context
/// and never rises above a notice. With it, a day-old unpushed commit is
/// `blocked` in the literal sense: `finish` refuses to close the session until
/// it is pushed or explicitly abandoned.
pub(crate) fn session_severity(age_ms: i64, push_session_branches: bool) -> StatusAdviceSeverity {
    match (push_session_branches, age_ms) {
        (false, age) if age >= PUSH_OVERDUE_MS => StatusAdviceSeverity::Notice,
        (false, _) => StatusAdviceSeverity::Info,
        (true, age) if age >= PUSH_OVERDUE_MS => StatusAdviceSeverity::Blocked,
        (true, age) if age >= PUSH_SOON_MS => StatusAdviceSeverity::Warning,
        (true, _) => StatusAdviceSeverity::Info,
    }
}

/// How loudly to report integration running ahead of upstream. Nothing is
/// blocked by it, so it tops out at a warning; a day is when a promotion stops
/// being "about to ship" and starts being the pile-up.
pub(crate) fn integration_severity(age_ms: i64) -> StatusAdviceSeverity {
    if age_ms >= PUSH_OVERDUE_MS {
        StatusAdviceSeverity::Warning
    } else {
        StatusAdviceSeverity::Notice
    }
}

/// Human-readable age for advice text, coarse on purpose.
pub(crate) fn describe_age(age_ms: i64) -> String {
    let hours = age_ms.max(0) / 3_600_000;
    match hours {
        0 => format!("{} minute(s)", age_ms.max(0) / 60_000),
        1..=47 => format!("{hours} hour(s)"),
        _ => format!("{} day(s)", hours / 24),
    }
}
