//! Keeping a few sample messages per kind of failure.

use super::*;

/// Entries of `checkout_snapshot_failure_sample` kept per recorded run.
const FAILURE_SAMPLE_MAX: usize = 5;

/// Characters of a sampled failure message.
const FAILURE_SAMPLE_MESSAGE_MAX: usize = 120;

impl SnapshotError {
    /// A short message for the failure sample: no path, no id and no file
    /// name. The variants that name paths say only how many; a Git or I/O
    /// detail is reduced word by word (a word holding a path separator, a
    /// run of three or more digits or a long hexadecimal id is replaced).
    pub(super) fn sample_message(&self) -> String {
        let count = |paths: &[String], what: &str| format!("{} {what}", paths.len());
        let detail = match self {
            Self::SubmoduleUnsaved { paths } => return count(paths, "submodule path(s) not saved"),
            Self::NestedRepository { paths } => {
                return count(paths, "untracked nested repository path(s)");
            }
            Self::IndexFlags { paths } => return count(paths, "flagged index path(s)"),
            Self::TooLarge { largest, .. } => {
                return format!(
                    "untracked content above the cap ({} largest named)",
                    largest.len()
                );
            }
            Self::Deadline => return "ran out of time".into(),
            Self::Sandboxed => return "sandboxed".into(),
            Self::Git(detail) | Self::Io(detail) | Self::EnvironmentDenied(detail) => detail,
        };
        let words = detail
            .split_whitespace()
            .map(|word| {
                let digits = word
                    .as_bytes()
                    .windows(3)
                    .any(|window| window.iter().all(u8::is_ascii_digit));
                let hex = word.len() >= 7 && word.bytes().all(|byte| byte.is_ascii_hexdigit());
                if word.contains('/') || word.contains('\\') {
                    "<path>"
                } else if hex || digits {
                    "<n>"
                } else {
                    word
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        words.chars().take(FAILURE_SAMPLE_MESSAGE_MAX).collect()
    }

    /// Add this failure to the run's bounded sample
    /// (`checkout_snapshot_failure_sample`: at most five `{cause, message}`
    /// entries), so a counter such as `checkout_snapshot_failed_io` comes with
    /// a cause.
    pub(super) fn record_sample(&self) {
        crate::phase_telemetry::attach_bounded_sample(
            "checkout_snapshot_failure_sample",
            serde_json::json!({"cause": self.cause(), "message": self.sample_message()}),
            FAILURE_SAMPLE_MAX,
        );
    }
}
