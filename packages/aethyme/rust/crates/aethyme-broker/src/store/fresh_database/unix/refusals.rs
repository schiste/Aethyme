//! Errors of fresh database publication.

use super::*;

pub(super) fn sqlite_probe_error(path: &Path, label: &str, code: i32) -> BrokerError {
    if code == SQLITE_PROBE_CAPACITY_REFUSAL {
        return refusal(format!(
            "{label} probe capacity (128 descriptors) is exhausted while SQLite retains files: {}",
            path.display()
        ));
    }
    let detail = if code == rusqlite::ffi::SQLITE_IOERR_FSTAT {
        "could not take a safe file metadata snapshot"
    } else {
        "could not securely open or validate the file"
    };
    refusal(format!(
        "{label} {detail} (SQLite probe code {code}): {}",
        path.display()
    ))
}

pub(super) fn refusal(message: impl Into<String>) -> BrokerError {
    BrokerError::InvalidRepositoryWorktreeBinding(message.into())
}

pub(super) fn io_error(path: &Path, source: std::io::Error) -> BrokerError {
    BrokerError::Io {
        path: path.to_path_buf(),
        source,
    }
}
