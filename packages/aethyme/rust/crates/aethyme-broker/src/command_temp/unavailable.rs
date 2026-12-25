//! Counting why a command keeps the inherited temp folder.

use super::*;

impl CreateFailure {
    pub(super) fn io(step: &'static str, error: &std::io::Error) -> Self {
        Self {
            step,
            cause: crate::checkout_trash::errno_cause(error),
        }
    }

    pub(crate) fn key(self) -> String {
        format!("{}.{}", self.step, self.cause)
    }
}

impl Unavailable {
    fn counter(&self) -> &'static str {
        match self {
            Self::Inherited => "command_temp_inherited",
            Self::PathTooLong => "command_temp_path_too_long",
            Self::Failed(_) => "command_temp_create_failed",
        }
    }

    /// Count it, with the cause of a failure.
    pub(super) fn record(&self) {
        crate::phase_telemetry::add(self.counter(), Duration::ZERO);
        if let Self::Failed(failure) = self {
            crate::phase_telemetry::add_keyed(
                "command_temp_create_failures",
                &failure.key(),
                Duration::ZERO,
            );
        }
    }
}
