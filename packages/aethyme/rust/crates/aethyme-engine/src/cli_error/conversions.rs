//! Errors that become runtime errors.

use super::*;

/// Propagating a bare message keeps its historical meaning: a runtime
/// failure. Front ends that want the usage exit code return
/// [`CliError::usage`] at the point where they detect misuse.
impl From<String> for CliError {
    fn from(message: String) -> Self {
        Self::runtime(message)
    }
}

impl From<&str> for CliError {
    fn from(message: &str) -> Self {
        Self::runtime(message.to_string())
    }
}

impl From<std::io::Error> for CliError {
    fn from(error: std::io::Error) -> Self {
        Self::runtime(error.to_string())
    }
}
