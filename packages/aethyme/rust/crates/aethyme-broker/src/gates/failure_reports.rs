//! Contention and TAP failure reports.

use super::*;

pub(super) fn is_resource_contention_error(command: &str, log_path: &Path) -> bool {
    // Storage exhaustion is never a verdict on the diff, and it does not depend
    // on which command hit it or where in the tree it surfaced. Checking it
    // before the cargo split is the whole point: a cargo gate whose *test* ran
    // out of space -- not its build -- leaves no `target/` context, so the
    // cargo branch below returned false and the run fell through to
    // `TestFailure`. That records a conclusive `Fail`, which the tree-hash
    // cache then replays on every resubmission of the same tree, so a full disk
    // condemns the very change that would free it (#222).
    if log_contains_any(log_path, &["no space left on device"]) {
        return true;
    }
    if !command_mentions_cargo(command) {
        return log_contains_any(
            log_path,
            &[
                "database is locked",
                "resource busy",
                "resource temporarily unavailable",
                "text file busy",
                "too many open files",
                "no space left on device",
            ],
        );
    }
    let Ok(log) = std::fs::read(log_path) else {
        return false;
    };
    let lower = String::from_utf8_lossy(&log).to_ascii_lowercase();
    let target_context = lower.contains(".fingerprint")
        || lower.contains("target/debug")
        || lower.contains("target/release")
        || lower.contains(".rlib")
        || lower.contains("build directory");
    if !target_context {
        return false;
    }

    const INFRA_PATTERNS: &[&str] = &[
        "extern location",
        "no such file or directory",
        "failed to lock",
        "failed to acquire",
        "failed to rename",
        "failed to remove",
        "failed to write",
        "file exists",
        "resource busy",
        "text file busy",
    ];
    INFRA_PATTERNS.iter().any(|pattern| lower.contains(pattern))
}

/// Completed TAP failure evidence can disambiguate shell exit 126. This never
/// creates a pass, and explicit timeout, resource and capture failures take
/// precedence. Partial, contradictory or oversized reports remain inconclusive.
pub(super) fn complete_tap_failure(log_path: &Path) -> bool {
    use std::io::Read;

    let Ok(file) = std::fs::File::open(log_path) else {
        return false;
    };
    let mut bytes = Vec::new();
    if file
        .take(bounded_log::MAX_LOG_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > bounded_log::MAX_LOG_BYTES
    {
        return false;
    }
    let Ok(log) = std::str::from_utf8(&bytes) else {
        return false;
    };
    tap_failure_report(log)
}

pub(super) fn tap_failure_report(log: &str) -> bool {
    let mut header = false;
    let mut plan = None;
    let mut points = 0_u64;
    let mut failed_point = false;
    let mut summary_started = false;
    let mut summary_metadata = [false; 2];
    let mut counts = [None; 6];
    for line in log.lines() {
        if line.trim_start().starts_with("Bail out!") {
            return false;
        }
        if line.starts_with("TAP version ") {
            if header || !matches!(line, "TAP version 13" | "TAP version 14") {
                return false;
            }
            header = true;
            continue;
        }
        if !header {
            if !line.is_empty() {
                return false;
            }
            continue;
        }
        if let Some(value) = line.strip_prefix("1..") {
            let Ok(count) = value.parse::<u64>() else {
                return false;
            };
            if summary_started || count == 0 || plan.replace(count).is_some() {
                return false;
            }
        } else if let Some((failed, rest)) = line
            .strip_prefix("not ok ")
            .map(|rest| (true, rest))
            .or_else(|| line.strip_prefix("ok ").map(|rest| (false, rest)))
        {
            let Some(number) = rest
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<u64>().ok())
            else {
                return false;
            };
            if summary_started || points.checked_add(1) != Some(number) {
                return false;
            }
            points = number;
            let directive = rest
                .split_once('#')
                .map(|(_, tail)| tail.trim_start().to_ascii_uppercase());
            failed_point |= failed
                && !directive
                    .as_deref()
                    .is_some_and(|tail| tail.starts_with("TODO") || tail.starts_with("SKIP"));
        } else if let Some(rest) = line.strip_prefix("# ") {
            let mut recognized = false;
            for (index, name) in ["tests", "pass", "fail", "cancelled", "skipped", "todo"]
                .iter()
                .enumerate()
            {
                if let Some(value) = rest
                    .strip_prefix(name)
                    .and_then(|value| value.strip_prefix(' '))
                {
                    recognized = true;
                    if plan != Some(points) || points == 0 {
                        return false;
                    }
                    summary_started = true;
                    let Ok(count) = value.parse::<u64>() else {
                        return false;
                    };
                    if counts[index].replace(count).is_some() {
                        return false;
                    }
                }
            }
            if summary_started && !recognized {
                let metadata = rest
                    .strip_prefix("suites ")
                    .and_then(|n| n.parse::<u64>().ok())
                    .map(|_| 0)
                    .or_else(|| {
                        rest.strip_prefix("duration_ms ")
                            .and_then(|n| n.parse::<f64>().ok())
                            .filter(|n| n.is_finite() && *n >= 0.0)
                            .map(|_| 1)
                    });
                let Some(index) = metadata else {
                    return false;
                };
                if std::mem::replace(&mut summary_metadata[index], true) {
                    return false;
                }
            }
        } else if !line.is_empty() && (summary_started || !line.starts_with([' ', '\t'])) {
            return false;
        }
    }
    let [
        Some(tests),
        Some(passed),
        Some(failed),
        Some(cancelled),
        Some(skipped),
        Some(todo),
    ] = counts
    else {
        return false;
    };
    let total = [passed, failed, skipped, todo]
        .into_iter()
        .try_fold(0_u64, u64::checked_add);
    header
        && plan == Some(points)
        && points > 0
        && failed_point
        && tests >= points
        && failed > 0
        && cancelled == 0
        && total == Some(tests)
}
