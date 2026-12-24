//! Error context and configuration errors.

use super::*;

pub(super) fn add_error_context(
    error: std::io::Error,
    action: &str,
    cleanup: std::io::Result<()>,
) -> std::io::Error {
    match cleanup {
        Ok(()) => error,
        Err(cleanup) => std::io::Error::other(format!("{error}; could not {action}: {cleanup}")),
    }
}

impl From<aethyme_config::ConfigSourceError> for ChangeClassificationError {
    fn from(error: aethyme_config::ConfigSourceError) -> Self {
        Self::Config(Box::new(error))
    }
}
