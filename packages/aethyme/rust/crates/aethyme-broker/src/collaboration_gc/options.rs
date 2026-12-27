//! Defaults and validation of the collection options.

use super::*;

impl Default for GcOptions {
    fn default() -> Self {
        Self {
            grace_ms: DEFAULT_GRACE_MS,
        }
    }
}

impl GcOptions {
    pub(super) fn now(&self) -> i64 {
        now_ms()
    }

    pub(super) fn validate(&self) -> Result<(), GcError> {
        if self.grace_ms < PLAN_TTL_MS {
            return Err(GcError::InvalidGrace {
                grace_ms: self.grace_ms,
            });
        }
        Ok(())
    }
}
