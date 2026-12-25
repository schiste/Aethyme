//! Building job protocol errors.

use super::*;

pub(super) fn other(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

pub(super) fn bounded(message: &str) -> String {
    message.chars().take(1024).collect()
}

pub(super) fn error(code: ErrorCode, message: impl std::fmt::Display) -> Error {
    Error {
        code,
        message: bounded(&message.to_string()),
    }
}

pub(super) fn job_error(value: JobError) -> Error {
    let code = match &value {
        JobError::Invalid(_) => ErrorCode::InvalidRequest,
        JobError::IdempotencyConflict => ErrorCode::IdempotencyConflict,
        JobError::NotFound(_) => ErrorCode::NotFound,
        _ => ErrorCode::Unavailable,
    };
    error(code, value)
}
