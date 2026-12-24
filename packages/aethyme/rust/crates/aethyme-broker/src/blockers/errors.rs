//! Source errors and digests.

use super::*;

pub(super) fn source_error(
    source: &'static str,
    error: impl std::fmt::Display,
) -> BlockerSourceError {
    BlockerSourceError {
        source,
        error: error.to_string(),
    }
}

pub(super) fn sqlite_error(error: rusqlite::Error) -> BrokerOpError {
    BrokerOpError::from(crate::BrokerError::from(error))
}

pub(super) fn host_read_error(error: rusqlite::Error) -> BrokerOpError {
    BrokerOpError::from(crate::HostOperationError::from(error))
}

pub(super) fn sha256_text(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
