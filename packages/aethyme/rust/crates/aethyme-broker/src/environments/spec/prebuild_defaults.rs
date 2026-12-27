//! Default values of prebuild settings.

use super::{
    DEFAULT_PREBUILD_KEEP, DEFAULT_PREBUILD_QUIET_MINUTES, DEFAULT_PREBUILD_TIMEOUT_SECONDS,
};

pub(super) fn default_prebuild_ref() -> String {
    "default_branch".into()
}

pub(super) fn default_quiet_minutes() -> u64 {
    DEFAULT_PREBUILD_QUIET_MINUTES
}

pub(super) fn default_prebuild_keep() -> usize {
    DEFAULT_PREBUILD_KEEP
}

pub(super) fn default_prebuild_timeout() -> u64 {
    DEFAULT_PREBUILD_TIMEOUT_SECONDS
}
