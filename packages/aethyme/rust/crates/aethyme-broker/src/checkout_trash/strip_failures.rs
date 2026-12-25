//! The failure of one strip move step.

use super::*;

/// Where a strip move failed and why: the step, the cause as a counter-safe
/// name ([`errno_cause`], a [`TrashOpenError`] cause, `not_in_pool`,
/// `no_name`, or for the record `cas_exhausted` / `store_error`), and the
/// message (which may name a path, and is never a metric key).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StripMoveFailure {
    pub(crate) step: StripMoveStep,
    pub(crate) cause: &'static str,
    pub(crate) message: String,
}

impl StripMoveFailure {
    pub(super) fn io(step: StripMoveStep, error: &std::io::Error) -> Self {
        Self {
            step,
            cause: errno_cause(error),
            message: error.to_string(),
        }
    }

    /// `<step>.<cause>`, the key it is counted under.
    pub(crate) fn key(&self) -> String {
        format!("{}.{}", self.step.code(), self.cause)
    }

    /// The phase counter of this failure, from a fixed mapping (a step and
    /// cause pair that is not listed counts as `..._<step>_other`).
    pub(crate) fn counter(&self) -> &'static str {
        macro_rules! counters {
            ($($step:literal => [$($cause:literal),+ $(,)?]),+ $(,)?) => {
                match (self.step.code(), self.cause) {
                    $($(
                        ($step, $cause) => {
                            concat!("checkout_strip_move_failed_", $step, "_", $cause)
                        }
                    )+)+
                    _ => "checkout_strip_move_failed_other",
                }
            };
        }
        counters! {
            "pool" => ["not_in_pool", "no_name"],
            "trash_open" => [
                "too_many_open_files", "no_space", "unsupported", "denied", "read_only",
                "not_found", "exists", "busy", "io", "not_a_directory", "interrupted",
                "other", "unknown", "not_private", "foreign_marker",
            ],
            "stat" => [
                "too_many_open_files", "denied", "not_found", "io", "interrupted",
                "other", "unknown",
            ],
            "record_pending" => ["cas_exhausted", "store_error"],
            "rename" => [
                "too_many_open_files", "no_space", "unsupported", "denied", "read_only",
                "not_found", "exists", "busy", "io", "not_a_directory", "interrupted",
                "other", "unknown",
            ],
        }
    }
}
