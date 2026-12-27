//! Environment errors in gate logs.

use super::*;

pub(super) fn is_environment_error(exit_code: i32, log_path: &Path) -> bool {
    if exit_code == 126 || exit_code == 127 {
        return true;
    }
    has_environment_error_diagnostic(log_path)
}

const ENVIRONMENT_ERROR_PATTERNS: &[&str] = &[
    ": command not found",
    "command not found",
    "not found on path",
    "executable file not found",
    "permission denied",
    "cannot execute",
];

pub(super) fn has_environment_error_diagnostic(log_path: &Path) -> bool {
    log_contains_any(log_path, ENVIRONMENT_ERROR_PATTERNS)
}

pub(super) fn contains_environment_error(lowercase: &str) -> bool {
    ENVIRONMENT_ERROR_PATTERNS
        .iter()
        .any(|pattern| lowercase.contains(pattern))
}

pub(super) fn log_contains_any(log_path: &Path, patterns: &[&str]) -> bool {
    let Ok(log) = std::fs::read(log_path) else {
        return false;
    };
    let lower = String::from_utf8_lossy(&log).to_ascii_lowercase();
    patterns.iter().any(|pattern| lower.contains(pattern))
}
