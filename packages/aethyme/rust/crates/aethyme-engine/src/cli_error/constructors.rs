//! Errors that become runtime errors.

use super::*;

impl CliError {
    /// A usage error. The router exits 2 for these.
    pub fn usage(message: impl Into<String>) -> Self {
        Self {
            kind: CliErrorKind::Usage,
            message: message.into(),
        }
    }

    /// A runtime failure. The router exits 1 for these.
    pub fn runtime(message: impl Into<String>) -> Self {
        Self {
            kind: CliErrorKind::Runtime,
            message: message.into(),
        }
    }
}
