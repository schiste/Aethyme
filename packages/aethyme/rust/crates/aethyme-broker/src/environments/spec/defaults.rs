//! Default values of other settings.

use super::{DEFAULT_IDLE_SECONDS, DEFAULT_MIN_ACTIVE_SECONDS, DEFAULT_OUTCOME_WINDOWS};

pub(super) fn default_outcome_windows() -> u32 {
    DEFAULT_OUTCOME_WINDOWS
}

pub(super) fn default_idle_seconds() -> u64 {
    DEFAULT_IDLE_SECONDS
}

pub(super) fn default_route_domain() -> String {
    "localhost".into()
}

pub(super) fn default_min_active_seconds() -> u64 {
    DEFAULT_MIN_ACTIVE_SECONDS
}
