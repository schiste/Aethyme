//! Values a file rule policy has when unset.

use super::*;

pub(super) fn default_max_functions() -> u64 {
    DEFAULT_MAX_FUNCTIONS
}

pub(super) fn default_functions_level() -> FileRuleLevel {
    FileRuleLevel::Error
}

pub(super) fn default_max_lines() -> u64 {
    DEFAULT_MAX_LINES
}

pub(super) fn default_lines_level() -> FileRuleLevel {
    FileRuleLevel::Warning
}
