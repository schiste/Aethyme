//! Validating a policy and a request.

use super::*;

impl ProjectPolicy {
    pub(super) fn validate(&self) -> Result<(), BudgetError> {
        id(&self.authorization)?;
        id(&self.price_profile)?;
        self.cap.validate()?;
        self.recovery_headroom.validate()?;
        self.mandatory_headroom.validate()?;
        if self.cap.zero()
            || !self
                .recovery_headroom
                .add(self.mandatory_headroom)?
                .within(self.cap)
            || self.max_root_reservations == 0
            || self.max_root_reservations > 4096
        {
            return Err(BudgetError::Invalid("project policy bounds".into()));
        }
        Ok(())
    }
}

impl WorkKind {
    pub(super) fn optional(self) -> bool {
        self == Self::OptionalAnalysis
    }

    pub(super) fn recovery(self) -> bool {
        self == Self::Recovery
    }
}

impl Request {
    pub(super) fn validate(&self) -> Result<(), BudgetError> {
        id(&self.nonce)?;
        id(&self.recipe)?;
        self.units.validate()?;
        if self.units.zero()
            || self.max_attempts == 0
            || self.max_attempts > 8
            || self.deadline_ms < 0
        {
            return Err(BudgetError::Invalid("request bounds".into()));
        }
        Ok(())
    }
}
