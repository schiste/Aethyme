//! Lifecycle error codes and retry backoff.

use super::LifecycleError;
use crate::environments::store::StoreError;
use crate::resources::HostResourceError;

/// How long the sweep waits before retrying a destroy that has failed
/// `failures` times: 30 s, doubling, at most 30 minutes (#1521).
pub(crate) fn destroy_retry_backoff_ms(failures: usize) -> i64 {
    let exponent = failures.saturating_sub(1).min(6) as u32;
    (30_000_i64 << exponent).min(30 * 60 * 1000)
}

impl LifecycleError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Store(StoreError::NotFound(_)) => "not_found",
            Self::Store(_) => "store_error",
            Self::Resources(HostResourceError::Conflict { .. }) => "capacity_timeout",
            Self::Resources(_) => "resource_error",
            Self::Driver(error) => error.code(),
            Self::WrongPhase { .. } => "wrong_phase",
            Self::ReconfigureRequired { .. } => "reconfigure_required",
            Self::RecreateRequired { .. } => "recreate_required",
            Self::NotActive { .. } => "not_active",
            Self::NotApproved(refusal) => refusal.code,
            Self::Io(_) => "io_error",
        }
    }

    /// The hook log run holding this failure's output, if any (#1522).
    pub fn log_run(&self) -> Option<&super::super::logs::LogRun> {
        match self {
            Self::Driver(error) => error.log_run(),
            _ => None,
        }
    }
}
