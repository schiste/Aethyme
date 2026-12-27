//! Error codes and constructors of driver errors.

use super::DriverError;
use crate::environments::logs::LogRun;

impl DriverError {
    /// Stable code for JSON output and `last_error`.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Io { .. } => "io_error",
            Self::HookFailed { .. } => "hook_failed",
            Self::Timeout { .. } => "hook_timeout",
            Self::Preempted { .. } => "hook_preempted",
            Self::InvalidReceipt { .. } => "invalid_receipt",
            Self::StartExited { .. } => "start_exited",
            Self::Unhealthy { .. } => "unhealthy",
            Self::Unproven { .. } => "identity_unproven",
            Self::Engine(_) => "engine_error",
            Self::Unsupported(_) => "unsupported",
        }
    }

    /// The log run holding this failure's output, when it came from a hook.
    pub fn log_run(&self) -> Option<&LogRun> {
        match self {
            Self::HookFailed { log, .. } | Self::Timeout { log, .. } => log.as_ref(),
            _ => None,
        }
    }
}

pub(crate) fn io(what: impl Into<String>) -> impl FnOnce(std::io::Error) -> DriverError {
    let what = what.into();
    move |source| DriverError::Io { what, source }
}
