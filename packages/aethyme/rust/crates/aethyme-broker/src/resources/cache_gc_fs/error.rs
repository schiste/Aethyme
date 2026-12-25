//! The error of cache filesystem work.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CacheGcFsError {
    pub code: &'static str,
    pub message: String,
}

impl CacheGcFsError {
    pub(super) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for CacheGcFsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}
