//! Why a saved context was refused.

use super::*;

impl ContextRefusal {
    pub(super) fn volume(condition: String) -> Self {
        Self {
            prefix: SERVICE_CONTEXT_VOLUME_REFUSED,
            condition,
        }
    }

    pub(super) fn identity(condition: &str) -> Self {
        Self {
            prefix: SERVICE_CONTEXT_IDENTITY_REFUSED,
            condition: condition.to_owned(),
        }
    }

    pub(super) fn into_error(self) -> io::Error {
        io::Error::other(format!(
            "service job context identity changed ({}: {})",
            self.prefix, self.condition
        ))
    }
}
